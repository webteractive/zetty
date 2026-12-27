//! A session: the program on its pty, and the terminal its output feeds.

use std::io::{self, ErrorKind};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Child;
use std::time::Duration;

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

use crate::pty;
use crate::vt::Vt;

/// Most input held for a program that is not reading it. Past this, query
/// replies are dropped, and the holder stops reading clients until it drains.
pub const INPUT_BACKLOG_MAX: usize = 8 * 1024 * 1024;

/// Most output read in one `pump`, so one busy program cannot starve the
/// holder's other work.
const PUMP_MAX: usize = 1024 * 1024;

/// The widest and tallest terminal a session takes: past any screen, so a
/// size from a view (a peer's, say) can't make it allocate without bound.
pub const MAX_COLS: u16 = 2000;
pub const MAX_ROWS: u16 = 1000;

/// A size a screen could show: from 1x1 to `MAX_COLS`x`MAX_ROWS`.
pub fn check_size(cols: u16, rows: u16) -> io::Result<()> {
    if (1..=MAX_COLS).contains(&cols) && (1..=MAX_ROWS).contains(&rows) {
        Ok(())
    } else {
        Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("size must be from 1x1 to {MAX_COLS}x{MAX_ROWS}"),
        ))
    }
}

pub struct Session {
    master: OwnedFd,
    child: Child,
    vt: Vt,
    answering: bool,
    exit: Option<i32>,
    /// Input not yet taken by the pty, oldest first, from `input_pos` on.
    input: Vec<u8>,
    input_pos: usize,
}

fn vt_err(e: String) -> io::Error {
    io::Error::other(e)
}

impl Session {
    pub fn spawn(
        command: &[String],
        cwd: &Path,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
    ) -> io::Result<Session> {
        Session::spawn_after(command, cwd, env, cols, rows, &[])
    }

    /// Like `spawn`, with `prelude` written into the screen before the
    /// program starts. Replies the prelude provokes go nowhere.
    pub fn spawn_after(
        command: &[String],
        cwd: &Path,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
        prelude: &[u8],
    ) -> io::Result<Session> {
        check_size(cols, rows)?;
        let (master, slave) = pty::open(cols, rows)?;
        let mut vt = Vt::new(cols, rows).map_err(vt_err)?;
        if !prelude.is_empty() {
            let _ = vt.write(prelude);
        }
        let child = pty::spawn(&slave, command, cwd, env)?;
        drop(slave);
        Ok(Session {
            master,
            child,
            vt,
            answering: true,
            exit: None,
            input: Vec::new(),
            input_pos: 0,
        })
    }

    pub fn master_fd(&self) -> BorrowedFd<'_> {
        self.master.as_fd()
    }

    /// Reads whatever the program has written, feeds it to the terminal, and
    /// returns it for clients. Empty when nothing was ready. Never blocks.
    pub fn pump(&mut self) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut buf = [0u8; 64 * 1024];
        while out.len() < PUMP_MAX {
            match nix::unistd::read(&self.master, &mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(Errno::EAGAIN) => break,
                Err(Errno::EINTR) => continue,
                // Linux reports EIO once the program side of the pty is closed.
                Err(Errno::EIO) => break,
                Err(e) => return Err(e.into()),
            }
        }
        if !out.is_empty() {
            let replies = self.vt.write(&out);
            // A program that asks and never reads its answers gets no more
            // of them once the backlog is full.
            if self.answering
                && !replies.is_empty()
                && self.input_backlog() + replies.len() <= INPUT_BACKLOG_MAX
            {
                self.queue_input(&replies);
            }
        }
        self.flush_input()?;
        Ok(out)
    }

    /// Adds bytes for the program behind any already waiting. Nothing is
    /// written until `flush_input` (or `pump`) runs.
    pub fn queue_input(&mut self, bytes: &[u8]) {
        if self.input_pos == self.input.len() {
            self.input.clear();
            self.input_pos = 0;
        }
        self.input.extend_from_slice(bytes);
    }

    /// Input queued and not yet taken by the pty.
    pub fn input_backlog(&self) -> usize {
        self.input.len() - self.input_pos
    }

    /// Forgets queued input: the terminal has closed and will take no more.
    pub fn drop_input(&mut self) {
        self.input.clear();
        self.input_pos = 0;
    }

    /// Writes as much queued input as the pty takes now. Never blocks.
    pub fn flush_input(&mut self) -> io::Result<()> {
        while self.input_pos < self.input.len() {
            let n = write_some(&self.master, &self.input[self.input_pos..])?;
            if n == 0 {
                break;
            }
            self.input_pos += n;
        }
        if self.input_pos == self.input.len() {
            self.input.clear();
            self.input_pos = 0;
        } else if self.input_pos > self.input.len() / 2 {
            self.input.drain(..self.input_pos);
            self.input_pos = 0;
        }
        Ok(())
    }

    /// Writes what the pty takes now of `bytes`; 0 when it is full.
    pub fn write_some(&self, bytes: &[u8]) -> io::Result<usize> {
        write_some(&self.master, bytes)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        check_size(cols, rows)?;
        pty::set_size(self.master.as_fd(), cols, rows)?;
        self.vt.resize(cols, rows).map_err(vt_err)
    }

    pub fn capture(&mut self, vt: bool) -> io::Result<String> {
        self.vt.capture(vt).map_err(vt_err)
    }

    /// The screen for a view of this size (`Vt::view_snapshot`).
    pub fn view_snapshot(&self, view: (u16, u16), clear_history: bool) -> io::Result<Vec<u8>> {
        self.vt
            .view_snapshot(view.0, view.1, clear_history)
            .map_err(vt_err)
    }

    pub fn capture_for_replay(&self) -> io::Result<Vec<u8>> {
        self.vt.capture_for_replay().map_err(vt_err)
    }

    /// While on, the terminal answers the program's queries itself. Off while
    /// a client is attached, whose own terminal answers instead.
    pub fn set_answering(&mut self, on: bool) {
        self.answering = on;
    }

    /// The program's exit status (128 + signal when killed), once it has exited.
    pub fn try_wait(&mut self) -> io::Result<Option<i32>> {
        if self.exit.is_none()
            && let Some(status) = self.child.try_wait()?
        {
            self.exit = Some(
                status
                    .code()
                    .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
            );
        }
        Ok(self.exit)
    }

    pub fn child_pid(&self) -> i32 {
        self.child.id() as i32
    }

    /// The process group in front on the terminal.
    pub fn foreground_pgid(&self) -> Option<i32> {
        // SAFETY: tcgetpgrp only reads the descriptor.
        let pg = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        (pg > 0).then_some(pg)
    }

    /// The name of the program in front, unless it is the session's own:
    /// the tool its command line names (`tool_name`), else its process name.
    pub fn foreground_name(&self) -> Option<String> {
        let pg = self.foreground_pgid()?;
        if pg == self.child_pid() {
            return None;
        }
        process_args(pg)
            .and_then(|argv| tool_name(&argv))
            .or_else(|| process_name(pg))
    }

    /// SIGHUP to the program's process group.
    pub fn hang_up(&mut self) {
        self.signal_group(libc::SIGHUP);
    }

    /// SIGKILL to the program's process group.
    pub fn kill_group(&mut self) {
        self.signal_group(libc::SIGKILL);
    }

    /// SIGHUP to every process in the program's session: an interactive
    /// shell puts each job in a group of its own, which a signal to the
    /// shell's group alone misses.
    pub fn hang_up_all(&mut self) {
        self.signal_session(libc::SIGHUP);
    }

    /// SIGKILL to every process in the program's session.
    pub fn kill_all(&mut self) {
        self.signal_session(libc::SIGKILL);
    }

    fn signal_session(&self, sig: i32) {
        self.signal_group(sig);
        for pid in session_members(self.child_pid()) {
            // SAFETY: plain kill(2).
            unsafe {
                libc::kill(pid, sig);
            }
        }
    }

    fn signal_group(&self, sig: i32) {
        // The program leads its own session, so its pid is its group id.
        // SAFETY: plain kill(2).
        unsafe {
            libc::kill(-self.child_pid(), sig);
        }
    }

    /// Waits up to `timeout` for the pty to have output.
    pub fn wait_readable(&self, timeout: Duration) -> io::Result<bool> {
        let mut fds = [PollFd::new(self.master.as_fd(), PollFlags::POLLIN)];
        let ms = timeout.as_millis().min(u16::MAX as u128) as u16;
        Ok(poll(&mut fds, PollTimeout::from(ms)).map_err(io::Error::from)? > 0)
    }
}

fn write_some(master: &OwnedFd, bytes: &[u8]) -> io::Result<usize> {
    loop {
        match nix::unistd::write(master, bytes) {
            Ok(n) => return Ok(n),
            Err(Errno::EINTR) => {}
            Err(Errno::EAGAIN) => return Ok(0),
            Err(e) => return Err(e.into()),
        }
    }
}

/// Processes whose session id is `sid`. The program leads its own session,
/// so its pid is the id, and its jobs keep it after the program exits.
fn session_members(sid: i32) -> Vec<i32> {
    // SAFETY: getsid only reads.
    all_pids()
        .into_iter()
        .filter(|&p| p > 1 && unsafe { libc::getsid(p) } == sid)
        .collect()
}

#[cfg(target_os = "macos")]
fn all_pids() -> Vec<i32> {
    // SAFETY: a null buffer asks for the count; the second call fills at
    // most `buf.len()` pids and returns how many it wrote.
    unsafe {
        let n = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if n <= 0 {
            return Vec::new();
        }
        let mut buf = vec![0i32; n as usize + 64];
        let bytes = (buf.len() * std::mem::size_of::<i32>()) as libc::c_int;
        let got = libc::proc_listallpids(buf.as_mut_ptr().cast(), bytes);
        buf.truncate(got.max(0) as usize);
        buf
    }
}

#[cfg(not(target_os = "macos"))]
fn all_pids() -> Vec<i32> {
    std::fs::read_dir("/proc")
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.file_name().to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn process_name(pid: i32) -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: proc_name writes at most the given length into the buffer.
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

#[cfg(target_os = "linux")]
fn process_name(pid: i32) -> Option<String> {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let name = comm.trim_end_matches('\n');
    (!name.is_empty()).then(|| name.to_owned())
}

/// Interpreters whose argv[0] hides the real tool (`perl /path/tool`): the
/// first argument that is not a flag names it. The app's list
/// (`ForegroundProcess.toolName`).
const INTERPRETERS: [&str; 6] = ["python", "node", "nodejs", "ruby", "perl", "php"];

/// The tool a command line runs: argv[0]'s base name (a native Claude's
/// process is named after its version; its argv[0] is `claude`), or for an
/// interpreter its script's, unless it runs bare (a REPL).
pub fn tool_name(argv: &[String]) -> Option<String> {
    let base = |s: &str| s.rsplit('/').next().unwrap_or(s).to_owned();
    let binary = base(argv.first()?.trim_start_matches('-'));
    if binary.is_empty() {
        return None;
    }
    let bare = binary.to_lowercase();
    let bare = bare.trim_matches(|c: char| c.is_ascii_digit() || c == '.');
    if !INTERPRETERS.contains(&bare) {
        return Some(binary);
    }
    match argv[1..].iter().find(|a| !a.starts_with('-')) {
        Some(script) => Some(base(script)),
        None => Some(binary),
    }
}

#[cfg(target_os = "macos")]
fn process_args(pid: i32) -> Option<Vec<String>> {
    // KERN_PROCARGS2: argc, then the executable's path, padding NULs, then
    // argc NUL-terminated arguments (then the environment).
    let mut argmax: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: sysctl writes at most `size` bytes into argmax.
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (&mut argmax as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 || argmax <= 0 {
        return None;
    }
    let mut buf = vec![0u8; argmax as usize];
    let mut size = buf.len();
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    // SAFETY: sysctl writes at most `size` bytes into buf.
    let ok = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 || size < 4 {
        return None;
    }
    buf.truncate(size);
    let argc = i32::from_ne_bytes(buf[..4].try_into().ok()?).max(0) as usize;
    let rest = &buf[4..];
    let path_end = rest.iter().position(|&b| b == 0)?;
    let args_start = path_end + rest[path_end..].iter().position(|&b| b != 0)?;
    let argv: Vec<String> = rest[args_start..]
        .split(|&b| b == 0)
        .take(argc)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    (!argv.is_empty()).then_some(argv)
}

#[cfg(target_os = "linux")]
fn process_args(pid: i32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let argv: Vec<String> = raw
        .split(|&b| b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    (!argv.is_empty()).then_some(argv)
}
