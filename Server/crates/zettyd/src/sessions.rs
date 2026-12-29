//! Starting and ending sessions: one holder process each.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use zetty_proto::{Msg, SessionInfo};

use crate::registry::{Registry, holder_call, nobody_listening};
use crate::spawn::spawn_holder;

/// Kill waits for the program to go: SIGHUP, then SIGKILL after 3 s.
pub const KILL_TIMEOUT: Duration = Duration::from_secs(8);
pub const DEFAULT_COLS: u16 = 80;
pub const DEFAULT_ROWS: u16 = 24;

pub struct SessionSpec {
    pub name: String,
    /// Empty means `$HOME`.
    pub cwd: String,
    /// Empty means the server's `$SHELL -l`.
    pub command: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Zero means the default size; the first client to attach resizes it.
    pub cols: u16,
    pub rows: u16,
    /// A saved screen the holder shows before the program starts.
    pub replay: Option<PathBuf>,
}

pub fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/".into())
}

/// The home of the app whose files zettyd reads (its handoffs, its
/// `agent-accounts.json`): `ZETTY_APP_HOME` when set, else `HOME`. A test
/// copy's zettyd runs under launchd with the account's `HOME`, which its
/// panes keep; its app lives under another home.
pub fn app_home() -> String {
    std::env::var("ZETTY_APP_HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .unwrap_or_else(home)
}

/// `$SHELL -l`; with no `SHELL` (a service gets none), the login shell
/// the password database names, then `/bin/sh`.
pub fn login_shell() -> Vec<String> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(passwd_shell)
        .unwrap_or_else(|| "/bin/sh".into());
    vec![shell, "-l".into()]
}

/// The user's login shell from the password database (`getpwuid_r`: the
/// server starts sessions from several threads).
pub fn passwd_shell() -> Option<String> {
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: an all-zero passwd is a valid value to be overwritten.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is to storage that outlives the call; the
    // strings it fills in point into `buf`.
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut pw,
            buf.as_mut_ptr(),
            buf.len(),
            &mut found,
        )
    };
    if rc != 0 || found.is_null() || pw.pw_shell.is_null() {
        return None;
    }
    // SAFETY: a NUL-terminated string inside `buf`.
    let shell = unsafe { std::ffi::CStr::from_ptr(pw.pw_shell) }
        .to_string_lossy()
        .into_owned();
    (!shell.is_empty()).then_some(shell)
}

/// Starts a holder for `spec` and registers it. The name must be valid and
/// free; a race for it is settled by the holder's bind.
pub fn start(registry: &Registry, holder_exe: &Path, spec: SessionSpec) -> io::Result<SessionInfo> {
    let cwd = if spec.cwd.is_empty() {
        home()
    } else {
        spec.cwd
    };
    let command = if spec.command.is_empty() {
        login_shell()
    } else {
        spec.command
    };
    let cols = if spec.cols == 0 {
        DEFAULT_COLS
    } else {
        spec.cols
    };
    let rows = if spec.rows == 0 {
        DEFAULT_ROWS
    } else {
        spec.rows
    };

    let mut args: Vec<OsString> = vec![
        "--dir".into(),
        registry.holders().into(),
        "--name".into(),
        spec.name.into(),
        "--cwd".into(),
        cwd.into(),
        "--cols".into(),
        cols.to_string().into(),
        "--rows".into(),
        rows.to_string().into(),
    ];
    if let Some(replay) = spec.replay {
        args.push("--replay".into());
        args.push(replay.into());
    }
    args.push("--".into());
    args.extend(command.into_iter().map(OsString::from));

    let (_, info) = spawn_holder(holder_exe, &args, &spec.env)?;
    registry.insert(info.clone());
    Ok(info)
}

/// Ends this holder of a session and waits for it to go. A session already
/// gone is fine, and so is one whose name now belongs to a newer holder:
/// that one is left alone (an end that arrives late must not reach it).
pub fn end(registry: &Registry, session: &SessionInfo) {
    let lock = registry.name_lock(&session.name);
    let _ordered = lock.lock().unwrap_or_else(|e| e.into_inner());
    end_unordered(registry, session);
}

fn end_unordered(registry: &Registry, session: &SessionInfo) {
    let current = registry.get(&session.name);
    if !current.is_some_and(|c| c.holder_pid == session.holder_pid) {
        return;
    }
    // Forgotten only once it is gone: one that did not answer (stopped,
    // wedged) stays listed while its pid lives, as the scan keeps it.
    match holder_call(registry.holders(), &session.name, Msg::Kill, KILL_TIMEOUT) {
        Ok(Msg::Exited { .. }) => registry.remove_if(&session.name, session.holder_pid),
        Err(e) if nobody_listening(registry.holders(), &session.name, &e) => {
            registry.remove_if(&session.name, session.holder_pid)
        }
        Ok(other) => eprintln!("zettyd: {} did not end: {other:?}", session.name),
        Err(e) => eprintln!("zettyd: {} did not end: {e}", session.name),
    }
}

/// Where the sessions being ended are written down, an empty file each named
/// `<name>@<holder pid>`, until each is gone: a server stopped before it
/// ended them all (an update restarts it) ends the rest as it starts again.
fn ending_dir(registry: &Registry) -> PathBuf {
    registry.holders().join("ending")
}

fn record(session: &SessionInfo) -> String {
    format!("{}@{}", session.name, session.holder_pid)
}

/// Ends `sessions` all at once (each may take its program's kill grace),
/// each written down until it is gone; one still running after its kill (a
/// stopped holder) stays written down for the next start.
pub fn end_many(registry: &Registry, sessions: &[SessionInfo]) {
    if sessions.is_empty() {
        return;
    }
    let dir = ending_dir(registry);
    let recorded = zetty_proto::local::ensure_private_dir(&dir).is_ok();
    if recorded {
        for session in sessions {
            if let Err(e) = std::fs::File::create(dir.join(record(session))) {
                eprintln!("zettyd: could not write down {} to end: {e}", session.name);
            }
        }
    }
    std::thread::scope(|scope| {
        for session in sessions {
            scope.spawn(|| end(registry, session));
        }
    });
    if recorded {
        for session in sessions {
            let still = registry
                .get(&session.name)
                .is_some_and(|c| c.holder_pid == session.holder_pid);
            if !still {
                let _ = std::fs::remove_file(dir.join(record(session)));
            }
        }
    }
}

/// At start, once the holders are scanned: ends each session written down
/// and not yet ended, while that same holder still runs under its name (a
/// newer one that took the name is left alone).
pub fn end_left_over(registry: &Registry) {
    let dir = ending_dir(registry);
    if !dir.exists() {
        return;
    }
    // Each record ends a session: only from a folder no one else can write.
    if let Err(e) = zetty_proto::local::ensure_private_dir(&dir) {
        eprintln!("zettyd: left the sessions written down to end alone: {e}");
        return;
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut left = Vec::new();
    for entry in entries.flatten() {
        let file = entry.file_name();
        let found = file
            .to_str()
            .and_then(|f| f.rsplit_once('@'))
            .and_then(|(name, pid)| {
                let pid: i32 = pid.parse().ok()?;
                registry.get(name).filter(|c| c.holder_pid == pid)
            });
        match found {
            Some(info) => left.push(info),
            None => {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    end_many(registry, &left);
}

/// Starts a session, first ending any holder still running under its name.
pub fn replace(
    registry: &Registry,
    holder_exe: &Path,
    spec: SessionSpec,
) -> io::Result<SessionInfo> {
    let lock = registry.name_lock(&spec.name);
    let _ordered = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = registry.get(&spec.name) {
        end_unordered(registry, &old);
    }
    start(registry, holder_exe, spec)
}
