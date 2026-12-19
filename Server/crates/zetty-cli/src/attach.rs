//! `zetty-rs session attach NAME`: this terminal becomes the session's, talking to
//! its holder directly (so a supervisor restart never interrupts it). There
//! is no detach key: every byte, Ctrl+\ included, goes to the program.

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

fn install_handlers(wake: &OwnedFd) {
    WAKE_FD.store(wake.as_raw_fd(), Ordering::Relaxed);
    for sig in [libc::SIGWINCH, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only writes to a pipe.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as *const () as usize;
            sa.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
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

/// Returns the exit code: 0 when the session ended or stdin closed.
pub fn run(name: &str) -> Result<u8, CliError> {
    let mut conn = client::holder(name)?;
    conn.set_timeout(None)?;
    let (cols, rows) = terminal_size().unwrap_or((80, 24));
    match client::request(&mut conn, Msg::Attach { cols, rows })? {
        Msg::Attached { .. } => {}
        other => return Err(client::unexpected(&other)),
    }
    let mut writer = conn.stream().try_clone()?;
    let mut reader = conn.stream().try_clone()?;
    let (wake_r, wake_w) = nix::unistd::pipe().map_err(io::Error::from)?;
    let (done_r, done_w) = nix::unistd::pipe().map_err(io::Error::from)?;
    install_handlers(&wake_w);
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

    let stdin = io::stdin();
    let mut buf = [0u8; 64 * 1024];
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
            break;
        }
        if readable(&mut fds, 0) {
            let mut wake = [0u8; 64];
            let n = nix::unistd::read(&wake_r, &mut wake).unwrap_or(0);
            if wake[..n].contains(&WAKE_QUIT) {
                break;
            }
            if let Some((cols, rows)) = terminal_size() {
                write_frame(&mut writer, &Frame::Control(Msg::Resize { cols, rows }))?;
            }
        }
        if readable(&mut fds, 2) {
            match stdin.lock().read(&mut buf) {
                // stdin closed: the attach ends, the session carries on.
                Ok(0) => break,
                Ok(n) => write_frame(&mut writer, &Frame::Input(buf[..n].to_vec()))?,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    // Ends the output thread if it is still waiting.
    let _ = writer.shutdown(std::net::Shutdown::Both);
    let status = output.join().unwrap_or(None);
    drop(raw);
    if let Some(status) = status {
        eprintln!("\r\n[session {name} ended: status {status}]");
    }
    Ok(0)
}
