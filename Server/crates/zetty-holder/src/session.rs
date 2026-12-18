//! A session: the program on its pty, and the terminal its output feeds.

use std::io::{self, ErrorKind};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Child;
use std::time::Duration;

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

use crate::pty;
use crate::vt::Vt;

pub struct Session {
    master: OwnedFd,
    child: Child,
    vt: Vt,
    answering: bool,
    exit: Option<i32>,
    /// Output read (and already fed to the terminal) while waiting to write
    /// input; handed to clients by the next `pump`.
    drained: Vec<u8>,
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
        if cols == 0 || rows == 0 {
            return Err(io::Error::new(ErrorKind::InvalidInput, "size must be at least 1x1"));
        }
        let (master, slave) = pty::open(cols, rows)?;
        let vt = Vt::new(cols, rows).map_err(vt_err)?;
        let child = pty::spawn(&slave, command, cwd, env)?;
        drop(slave);
        Ok(Session { master, child, vt, answering: true, exit: None, drained: Vec::new() })
    }

    pub fn master_fd(&self) -> BorrowedFd<'_> {
        self.master.as_fd()
    }

    /// Reads whatever the program has written, feeds it to the terminal, and
    /// returns it for clients. Empty when nothing was ready.
    pub fn pump(&mut self) -> io::Result<Vec<u8>> {
        let already_fed = std::mem::take(&mut self.drained);
        let mut out = Vec::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            match nix::unistd::read(&self.master, &mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(nix::errno::Errno::EAGAIN) => break,
                Err(nix::errno::Errno::EINTR) => continue,
                // Linux reports EIO once the program side of the pty is closed.
                Err(nix::errno::Errno::EIO) => break,
                Err(e) => return Err(e.into()),
            }
            if out.len() >= 1024 * 1024 {
                break;
            }
        }
        if !out.is_empty() {
            let replies = self.vt.write(&out);
            if self.answering && !replies.is_empty() {
                self.write_input(&replies)?;
            }
        }
        if already_fed.is_empty() {
            Ok(out)
        } else {
            let mut all = already_fed;
            all.append(&mut self.drained);
            all.extend_from_slice(&out);
            Ok(all)
        }
    }

    /// Writes all of `bytes` to the program, waiting while the pty is full.
    pub fn write_input(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut rest = bytes;
        while !rest.is_empty() {
            match nix::unistd::write(&self.master, rest) {
                Ok(n) => rest = &rest[n..],
                Err(nix::errno::Errno::EINTR) => {}
                Err(nix::errno::Errno::EAGAIN) => {
                    // The program is not reading yet. Keep draining its output
                    // into the terminal so it cannot block on a full pty while
                    // we block on it.
                    let mut buf = [0u8; 64 * 1024];
                    if let Ok(n) = nix::unistd::read(&self.master, &mut buf)
                        && n > 0
                    {
                        // Replies are dropped here: writing them would nest
                        // inside this write. The program re-asks if it must.
                        let _ = self.vt.write(&buf[..n]);
                        self.drained.extend_from_slice(&buf[..n]);
                    }
                    let mut fds = [PollFd::new(self.master.as_fd(), PollFlags::POLLOUT)];
                    poll(&mut fds, PollTimeout::from(50u8)).map_err(io::Error::from)?;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        if cols == 0 || rows == 0 {
            return Err(io::Error::new(ErrorKind::InvalidInput, "size must be at least 1x1"));
        }
        pty::set_size(self.master.as_fd(), cols, rows)?;
        self.vt.resize(cols, rows).map_err(vt_err)
    }

    pub fn capture(&mut self, vt: bool) -> io::Result<String> {
        self.vt.capture(vt).map_err(vt_err)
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
            self.exit = Some(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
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

    /// SIGHUP to the program's process group.
    pub fn hang_up(&mut self) {
        self.signal_group(libc::SIGHUP);
    }

    /// SIGKILL to the program's process group.
    pub fn kill_group(&mut self) {
        self.signal_group(libc::SIGKILL);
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
