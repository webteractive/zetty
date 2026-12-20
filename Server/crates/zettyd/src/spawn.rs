//! Starting holders. Each one leads its own session, gets nothing but
//! /dev/null and its ready pipe, and on macOS is its own responsible process,
//! so privacy grants (Full Disk Access, Accessibility, Screen Recording)
//! given to the holder reach every program in its session, whoever started it.

use std::ffi::{CString, OsString};
use std::io::{self, ErrorKind, Read};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use zetty_proto::SessionInfo;

/// How long a holder has to say it is listening.
pub const READY_TIMEOUT: Duration = Duration::from_secs(5);

/// The descriptor the holder's ready pipe lands on.
const READY_FD: i32 = 3;

/// Harness logins zettyd's own environment may carry (it was started from
/// an account's pane, say) that a holder must not pass on: a pane runs under
/// its own account, set through `--env`, or the harness's default login.
const NOT_PASSED_ON: [&str; 3] = ["CLAUDE_CONFIG_DIR", "CODEX_HOME", zetty_proto::HOLDER_ENV];

/// Variables zettyd set for itself (the Tailscale node's tuning, `TS_*`),
/// each with the value it had before, which a holder gets instead (None:
/// left out). A pane's own tsnet program or `tailscale` must not run
/// with the server's knobs.
static OWN_SETTINGS: std::sync::OnceLock<Vec<(OsString, Option<OsString>)>> =
    std::sync::OnceLock::new();

/// Records what setting zettyd's own environment changed: `before` is each
/// changed variable with its earlier value.
pub fn keep_from_holders(before: Vec<(OsString, Option<OsString>)>) {
    let _ = OWN_SETTINGS.set(before);
}

/// The environment a holder starts with.
fn holder_env() -> impl Iterator<Item = (OsString, OsString)> {
    let own = OWN_SETTINGS.get().map(Vec::as_slice).unwrap_or(&[]);
    std::env::vars_os()
        .filter(|(k, _)| !NOT_PASSED_ON.iter().any(|n| k.as_bytes() == n.as_bytes()))
        .filter_map(
            move |(k, v)| match own.iter().find(|(name, _)| *name == k) {
                Some((_, before)) => before.clone().map(|b| (k, b)),
                None => Some((k, v)),
            },
        )
}

#[cfg(target_os = "macos")]
const POSIX_SPAWN_SETSID: libc::c_short = 0x0400; // <sys/spawn.h>
#[cfg(not(target_os = "macos"))]
const POSIX_SPAWN_SETSID: libc::c_short = libc::POSIX_SPAWN_SETSID as libc::c_short;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// libquarantine/libsystem, used by Terminal-like apps: the spawned
    /// process becomes responsible for itself instead of inheriting the
    /// spawner's TCC identity.
    fn responsibility_spawnattrs_setdisclaim(
        attr: *mut libc::posix_spawnattr_t,
        disclaim: libc::c_int,
    ) -> libc::c_int;
}

fn check(rc: libc::c_int, what: &str) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::new(
            io::Error::from_raw_os_error(rc).kind(),
            format!("{what}: {}", io::Error::from_raw_os_error(rc)),
        ))
    }
}

fn cstring(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes)
        .map_err(|_| io::Error::new(ErrorKind::InvalidInput, "argument contains a NUL byte"))
}

struct Attr(libc::posix_spawnattr_t);
impl Drop for Attr {
    fn drop(&mut self) {
        unsafe { libc::posix_spawnattr_destroy(&mut self.0) };
    }
}

struct Actions(libc::posix_spawn_file_actions_t);
impl Drop for Actions {
    fn drop(&mut self) {
        unsafe { libc::posix_spawn_file_actions_destroy(&mut self.0) };
    }
}

/// Starts a holder with `args` (its command line without `--ready-fd`) and
/// `env`, its session's own variables, which go in its environment
/// (`zetty_proto::HOLDER_ENV`), never on its command line. Waits for its
/// ready line; returns its pid and what it reported.
pub fn spawn_holder(
    holder_exe: &Path,
    args: &[OsString],
    env: &[(String, String)],
) -> io::Result<(i32, SessionInfo)> {
    let (pid, line) = spawn_disclaimed(holder_exe, args, env)?;
    parse_ready(pid, &line)
}

/// Starts `holder_exe` with `args` as a holder is started (disclaimed, its
/// own session, nothing inherited but the ready pipe) and returns its pid
/// and the line it wrote to the ready pipe. Killed if it writes none in time.
/// A non-empty `env` reaches it as `zetty_proto::HOLDER_ENV`.
pub fn spawn_disclaimed(
    holder_exe: &Path,
    args: &[OsString],
    env: &[(String, String)],
) -> io::Result<(i32, String)> {
    let (read_end, write_end) = nix::unistd::pipe().map_err(io::Error::from)?;
    for fd in [&read_end, &write_end] {
        nix::fcntl::fcntl(
            fd,
            nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC),
        )?;
    }

    let exe = cstring(holder_exe.as_os_str().as_bytes())?;
    let mut argv_owned = vec![
        exe.clone(),
        cstring(b"--ready-fd")?,
        cstring(READY_FD.to_string().as_bytes())?,
    ];
    for a in args {
        argv_owned.push(cstring(a.as_bytes())?);
    }
    let mut argv: Vec<*mut libc::c_char> =
        argv_owned.iter().map(|c| c.as_ptr().cast_mut()).collect();
    argv.push(ptr::null_mut());
    let mut env_owned: Vec<CString> = holder_env()
        .filter_map(|(k, v)| {
            let mut kv = k.as_bytes().to_vec();
            kv.push(b'=');
            kv.extend_from_slice(v.as_bytes());
            CString::new(kv).ok()
        })
        .collect();
    if !env.is_empty() {
        let pairs = serde_json::to_string(env).map_err(io::Error::other)?;
        env_owned.push(cstring(
            format!("{}={pairs}", zetty_proto::HOLDER_ENV).as_bytes(),
        )?);
    }
    let mut envp: Vec<*mut libc::c_char> =
        env_owned.iter().map(|c| c.as_ptr().cast_mut()).collect();
    envp.push(ptr::null_mut());

    let pid = unsafe {
        let mut attr = Attr(std::mem::zeroed());
        check(
            libc::posix_spawnattr_init(&mut attr.0),
            "posix_spawnattr_init",
        )?;
        #[allow(unused_mut)]
        let mut flags = POSIX_SPAWN_SETSID
            | libc::POSIX_SPAWN_SETSIGDEF as libc::c_short
            | libc::POSIX_SPAWN_SETSIGMASK as libc::c_short;
        #[cfg(target_os = "macos")]
        {
            flags |= libc::POSIX_SPAWN_CLOEXEC_DEFAULT as libc::c_short;
        }
        check(
            libc::posix_spawnattr_setflags(&mut attr.0, flags),
            "posix_spawnattr_setflags",
        )?;
        // Every signal at its default and none blocked: the supervisor's own
        // dispositions must not reach the holder.
        let mut all: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut all);
        check(
            libc::posix_spawnattr_setsigdefault(&mut attr.0, &all),
            "posix_spawnattr_setsigdefault",
        )?;
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        check(
            libc::posix_spawnattr_setsigmask(&mut attr.0, &none),
            "posix_spawnattr_setsigmask",
        )?;
        #[cfg(target_os = "macos")]
        check(
            responsibility_spawnattrs_setdisclaim(&mut attr.0, 1),
            "responsibility_spawnattrs_setdisclaim",
        )?;

        let mut fa = Actions(std::mem::zeroed());
        check(
            libc::posix_spawn_file_actions_init(&mut fa.0),
            "posix_spawn_file_actions_init",
        )?;
        let devnull = c"/dev/null";
        check(
            libc::posix_spawn_file_actions_addopen(
                &mut fa.0,
                0,
                devnull.as_ptr(),
                libc::O_RDONLY,
                0,
            ),
            "addopen 0",
        )?;
        check(
            libc::posix_spawn_file_actions_addopen(
                &mut fa.0,
                1,
                devnull.as_ptr(),
                libc::O_WRONLY,
                0,
            ),
            "addopen 1",
        )?;
        check(
            libc::posix_spawn_file_actions_addopen(
                &mut fa.0,
                2,
                devnull.as_ptr(),
                libc::O_WRONLY,
                0,
            ),
            "addopen 2",
        )?;
        check(
            libc::posix_spawn_file_actions_adddup2(&mut fa.0, write_end.as_raw_fd(), READY_FD),
            "adddup2",
        )?;

        let mut pid: libc::pid_t = 0;
        check(
            libc::posix_spawn(
                &mut pid,
                exe.as_ptr(),
                &fa.0,
                &attr.0,
                argv.as_ptr(),
                envp.as_ptr(),
            ),
            "posix_spawn",
        )?;
        pid
    };
    drop(write_end);
    crate::reap::adopt(pid);

    match read_ready(read_end, READY_TIMEOUT) {
        Ok(line) => Ok((pid, line)),
        Err(e) => {
            unsafe { libc::kill(pid, libc::SIGKILL) };
            Err(e)
        }
    }
}

/// Reads one line from the pipe, giving up after `timeout`.
fn read_ready(fd: OwnedFd, timeout: Duration) -> io::Result<String> {
    let deadline = Instant::now() + timeout;
    let mut file = std::fs::File::from(fd);
    let mut line = Vec::new();
    let mut buf = [0u8; 4096];
    while !line.contains(&b'\n') {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                ErrorKind::TimedOut,
                "the holder did not say it was ready within 5 seconds",
            ));
        }
        let ms = left.as_millis().min(u16::MAX as u128) as u16;
        let mut fds = [PollFd::new(
            std::os::fd::AsFd::as_fd(&file),
            PollFlags::POLLIN,
        )];
        match poll(&mut fds, PollTimeout::from(ms)) {
            Ok(0) => continue,
            Ok(_) => {}
            Err(nix::errno::Errno::EINTR) => continue,
            Err(e) => return Err(e.into()),
        }
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => line.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
        if line.len() > 1024 * 1024 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "the holder's ready line is too long",
            ));
        }
    }
    if line.is_empty() {
        return Err(io::Error::new(
            ErrorKind::UnexpectedEof,
            "the holder exited before it was ready",
        ));
    }
    Ok(String::from_utf8_lossy(&line).trim_end().to_owned())
}

fn parse_ready(pid: i32, line: &str) -> io::Result<(i32, SessionInfo)> {
    let value: serde_json::Value = serde_json::from_str(line).map_err(|e| {
        io::Error::new(
            ErrorKind::InvalidData,
            format!("bad ready line from the holder ({e}): {line}"),
        )
    })?;
    if let Some(msg) = value.get("error").and_then(|m| m.as_str()) {
        return Err(io::Error::other(msg.to_owned()));
    }
    let info: SessionInfo =
        serde_json::from_value(value).map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
    Ok((pid, info))
}
