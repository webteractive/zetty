//! `zetty-rs session attach NAME`: this terminal becomes the session's, talking to
//! its holder directly (so a supervisor restart never interrupts it). There
//! is no detach key: every byte, Ctrl+\ included, goes to the program.
//!
//! Except two APC strings, which no key produces: `ESC _ zetty-hidden ESC \`
//! says this view went off screen, `ESC _ zetty-shown ESC \` that it is back,
//! and the holder sizes the session to the smallest view shown. The Mac
//! serving another Mac's view of a pane writes them into this attach's input
//! (`RemoteServer`): bytes written before it starts wait in the pty, where a
//! signal would have ended it.

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicI32, Ordering};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::termios::{SetArg, Termios, cfmakeraw, tcgetattr, tcsetattr};
use zetty_proto::{Frame, Msg, read_frame, write_frame};

use crate::client::{self, CliError};

const WAKE_RESIZE: u8 = 1;
const WAKE_QUIT: u8 = 2;

/// The write end of the wake pipe, for signal handlers.
static WAKE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(sig: libc::c_int) {
    let byte = if sig == libc::SIGWINCH {
        WAKE_RESIZE
    } else {
        WAKE_QUIT
    };
    let fd = WAKE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        // SAFETY: write(2) is async-signal-safe.
        unsafe { libc::write(fd, (&raw const byte).cast(), 1) };
    }
}

/// Signals that end the attach, besides SIGWINCH which resizes. SIGINT
/// and SIGQUIT come only from outside (raw mode sends Ctrl+C and Ctrl+\
/// to the program as bytes), and must not leave the terminal raw either.
const SIGNALS: [libc::c_int; 5] = [
    libc::SIGWINCH,
    libc::SIGTERM,
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
];

/// The attach's signal handlers, until dropped: then the ones before are
/// back, and nothing writes to the wake pipe, which may be closed after.
struct Handlers {
    before: Vec<(libc::c_int, libc::sigaction)>,
}

impl Handlers {
    fn install(wake: &OwnedFd) -> Handlers {
        WAKE_FD.store(wake.as_raw_fd(), Ordering::Relaxed);
        let mut before = Vec::new();
        for sig in SIGNALS {
            // SAFETY: the handler only writes to a pipe; `old` is filled by
            // sigaction.
            unsafe {
                let mut sa: libc::sigaction = std::mem::zeroed();
                sa.sa_sigaction = on_signal as *const () as usize;
                sa.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut sa.sa_mask);
                let mut old: libc::sigaction = std::mem::zeroed();
                if libc::sigaction(sig, &sa, &mut old) == 0 {
                    before.push((sig, old));
                }
            }
        }
        Handlers { before }
    }
}

impl Drop for Handlers {
    fn drop(&mut self) {
        for (sig, old) in &self.before {
            // SAFETY: puts back what sigaction returned.
            unsafe {
                libc::sigaction(*sig, old, std::ptr::null_mut());
            }
        }
        WAKE_FD.store(-1, Ordering::Relaxed);
    }
}

/// The terminal's size, if stdin is one.
pub fn terminal_size() -> Option<(u16, u16)> {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: TIOCGWINSZ fills one winsize.
    let rc = unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCGWINSZ, &mut ws) };
    (rc == 0 && ws.ws_col > 0 && ws.ws_row > 0).then_some((ws.ws_col, ws.ws_row))
}

/// Raw mode on stdin until dropped.
struct RawMode {
    saved: Termios,
}

impl RawMode {
    fn enable() -> io::Result<Option<RawMode>> {
        let stdin = io::stdin();
        let Ok(saved) = tcgetattr(stdin.as_fd()) else {
            return Ok(None);
        }; // not a terminal
        let mut raw = saved.clone();
        cfmakeraw(&mut raw);
        tcsetattr(stdin.as_fd(), SetArg::TCSANOW, &raw).map_err(io::Error::from)?;
        Ok(Some(RawMode { saved }))
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = tcsetattr(io::stdin().as_fd(), SetArg::TCSANOW, &self.saved);
    }
}

fn readable(fds: &mut [PollFd<'_>], i: usize) -> bool {
    fds[i]
        .revents()
        .is_some_and(|r| r.intersects(PollFlags::POLLIN | PollFlags::POLLHUP | PollFlags::POLLERR))
}

/// Why the keyboard loop stopped.
enum Stop {
    /// stdin closed, or a signal asked the attach to end.
    Asked,
    /// The output side ended: the session's end, or the connection's.
    Output,
}

/// Returns the exit code: 0 when the session ended, stdin closed or a
/// signal ended the attach; 1 when the connection was lost first.
pub fn run(name: &str) -> Result<u8, CliError> {
    let mut conn = client::holder(name)?;
    conn.set_timeout(None)?;
    let (cols, rows) = terminal_size().unwrap_or((80, 24));
    // An older holder takes the size of the last attach or resize, and
    // does not know visibility: it is never told.
    let shared = match client::request(
        &mut conn,
        Msg::Attach {
            cols,
            rows,
            shown: true,
        },
    )? {
        Msg::Attached { shared, .. } => shared,
        other => return Err(client::unexpected(&other)),
    };
    // The Mac serving another Mac's view of a server pane asks, and then
    // drops the take-over an older holder needs (`ServedViewSizing`). Written
    // before the holder's first frame, the screen.
    if shared && std::env::var_os(MARK_SHARED_VARIABLE).is_some() {
        let mut stdout = io::stdout().lock();
        stdout.write_all(MARK_SHARED)?;
        stdout.flush()?;
    }
    let mut writer = conn.stream().try_clone()?;
    let mut reader = conn.stream().try_clone()?;
    let (wake_r, wake_w) = nix::unistd::pipe().map_err(io::Error::from)?;
    let (done_r, done_w) = nix::unistd::pipe().map_err(io::Error::from)?;
    // Dropped before the pipes (declared after them): no handler writes
    // to a closed descriptor, or one reused since.
    let handlers = Handlers::install(&wake_w);
    let raw = RawMode::enable()?;

    // Output and the session's end arrive on their own thread, so a full
    // terminal never stops keystrokes going the other way.
    let output = std::thread::spawn(move || {
        let mut stdout = io::stdout().lock();
        let mut status = None;
        while let Ok(Some(frame)) = read_frame(&mut reader) {
            match frame {
                Frame::Output(bytes) => {
                    if stdout
                        .write_all(&bytes)
                        .and_then(|_| stdout.flush())
                        .is_err()
                    {
                        break;
                    }
                }
                Frame::Control(Msg::Exited { status: s }) => {
                    status = Some(s);
                    break;
                }
                _ => {}
            }
        }
        let _ = nix::unistd::write(&done_w, &[1]);
        status
    });

    let stopped = keyboard(&mut writer, &wake_r, &done_r, shared);
    // Ends the output thread if it is still waiting, and waits for it, so
    // nothing reaches the terminal once it is back to how it was.
    let _ = writer.shutdown(std::net::Shutdown::Both);
    let status = output.join().unwrap_or(None);
    drop(raw);
    drop(handlers);
    let stopped = stopped?;
    match (status, stopped) {
        (Some(status), _) => {
            eprintln!("\r\n[session {name} ended: status {status}]");
            Ok(0)
        }
        (None, Stop::Asked) => Ok(0),
        (None, Stop::Output) => {
            eprintln!("\r\n[the connection to session {name} was lost]");
            Ok(client::EXIT_ERROR)
        }
    }
}

/// Sends keystrokes and resizes until stdin closes, a signal ends the
/// attach, or the output side stops.
fn keyboard(
    writer: &mut std::os::unix::net::UnixStream,
    wake_r: &OwnedFd,
    done_r: &OwnedFd,
    shared: bool,
) -> Result<Stop, CliError> {
    let stdin = io::stdin();
    let mut buf = [0u8; 64 * 1024];
    // The start of a visibility marker a read cut off.
    let mut carry: Vec<u8> = Vec::new();
    loop {
        let stdin_fd: BorrowedFd<'_> = stdin.as_fd();
        let mut fds = [
            PollFd::new(wake_r.as_fd(), PollFlags::POLLIN),
            PollFd::new(done_r.as_fd(), PollFlags::POLLIN),
            PollFd::new(stdin_fd, PollFlags::POLLIN),
        ];
        match poll(&mut fds, PollTimeout::NONE) {
            Ok(_) => {}
            Err(nix::errno::Errno::EINTR) => continue,
            Err(e) => return Err(io::Error::from(e).into()),
        }
        if readable(&mut fds, 1) {
            return Ok(Stop::Output);
        }
        if readable(&mut fds, 0) {
            let mut wake = [0u8; 64];
            let n = nix::unistd::read(wake_r, &mut wake).unwrap_or(0);
            if wake[..n].contains(&WAKE_QUIT) {
                return Ok(Stop::Asked);
            }
            if let Some((cols, rows)) = terminal_size() {
                write_frame(writer, &Frame::Control(Msg::Resize { cols, rows }))?;
            }
        }
        if readable(&mut fds, 2) {
            match stdin.lock().read(&mut buf) {
                // stdin closed: the attach ends, the session carries on.
                Ok(0) => return Ok(Stop::Asked),
                Ok(n) => {
                    let mut chunk = std::mem::take(&mut carry);
                    chunk.extend_from_slice(&buf[..n]);
                    let split = split_visibility(&chunk);
                    carry = split.carry;
                    if let Some(shown) = split.shown.filter(|_| shared) {
                        write_frame(writer, &Frame::Control(Msg::Visibility { shown }))?;
                    }
                    if !split.input.is_empty() {
                        write_frame(writer, &Frame::Input(split.input))?;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
}

const MARK_SHARED_VARIABLE: &str = "ZETTY_MARK_SHARED";
const MARK_SHARED: &[u8] = b"\x1b_zetty-shared\x1b\\";
const HIDDEN: &[u8] = b"\x1b_zetty-hidden\x1b\\";
const SHOWN: &[u8] = b"\x1b_zetty-shown\x1b\\";

struct Split {
    /// What goes to the program.
    input: Vec<u8>,
    /// The last marker's: the view is on screen.
    shown: Option<bool>,
    /// A marker's start at the end, held for the next read.
    carry: Vec<u8>,
}

/// Takes the visibility markers out of a chunk of input. Only a tail of
/// three bytes or more that starts a marker is held back: a lone Escape, or
/// Alt+_, goes out at once.
fn split_visibility(chunk: &[u8]) -> Split {
    let mut input = Vec::with_capacity(chunk.len());
    let mut shown = None;
    let mut i = 0;
    while i < chunk.len() {
        let rest = &chunk[i..];
        if rest.starts_with(HIDDEN) {
            shown = Some(false);
            i += HIDDEN.len();
        } else if rest.starts_with(SHOWN) {
            shown = Some(true);
            i += SHOWN.len();
        } else if rest.len() >= 3 && (HIDDEN.starts_with(rest) || SHOWN.starts_with(rest)) {
            return Split {
                input,
                shown,
                carry: rest.to_vec(),
            };
        } else {
            input.push(chunk[i]);
            i += 1;
        }
    }
    Split {
        input,
        shown,
        carry: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_leave_the_input_and_the_last_one_counts() {
        let s = split_visibility(b"a\x1b_zetty-hidden\x1b\\b\x1b_zetty-shown\x1b\\c");
        assert_eq!(s.input, b"abc");
        assert_eq!(s.shown, Some(true));
        assert!(s.carry.is_empty());
    }

    #[test]
    fn a_marker_cut_by_a_read_is_held_for_the_next() {
        let first = split_visibility(b"ab\x1b_zetty-hid");
        assert_eq!(first.input, b"ab");
        assert_eq!(first.shown, None);
        let mut next = first.carry;
        next.extend_from_slice(b"den\x1b\\x");
        let second = split_visibility(&next);
        assert_eq!(second.input, b"x");
        assert_eq!(second.shown, Some(false));
    }

    #[test]
    fn escape_and_alt_underscore_go_out_at_once() {
        for keys in [&b"\x1b"[..], b"\x1b_", b"\x1b[A"] {
            let s = split_visibility(keys);
            assert_eq!(s.input, keys);
            assert!(s.carry.is_empty());
        }
    }
}
