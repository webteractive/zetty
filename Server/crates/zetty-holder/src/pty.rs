//! The pseudo-terminal: opening it at a size, resizing it, starting the
//! session's program on it.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use nix::pty::{Winsize, openpty};

fn winsize(cols: u16, rows: u16) -> Winsize {
    Winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

/// Opens a pty already at `cols` x `rows`, so the program never sees another
/// size first. Returns (master, slave); the master is non-blocking, and
/// both are close-on-exec, so the program gets the slave only as its
/// stdin, stdout and stderr, never as a stray descriptor of its own.
pub fn open(cols: u16, rows: u16) -> io::Result<(OwnedFd, OwnedFd)> {
    let pair = openpty(Some(&winsize(cols, rows)), None).map_err(io::Error::from)?;
    let flags = OFlag::from_bits_truncate(fcntl(&pair.master, FcntlArg::F_GETFL)?);
    fcntl(&pair.master, FcntlArg::F_SETFL(flags | OFlag::O_NONBLOCK))?;
    fcntl(&pair.master, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
    fcntl(&pair.slave, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
    Ok((pair.master, pair.slave))
}

pub fn set_size(master: BorrowedFd<'_>, cols: u16, rows: u16) -> io::Result<()> {
    let ws = winsize(cols, rows);
    // SAFETY: TIOCSWINSZ reads one winsize from the pointer.
    let rc = unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
    if rc == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Starts `command` as the leader of a new session whose controlling terminal
/// is `slave`, with the pty as its stdin, stdout and stderr. A command
/// whose env names no TERM gets `default_term_in`'s.
pub fn spawn(
    slave: &OwnedFd,
    command: &[String],
    cwd: &Path,
    env: &[(String, String)],
) -> io::Result<Child> {
    let (program, args) = command
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(cwd);
    if !env.iter().any(|(k, _)| k == "TERM") {
        cmd.env("TERM", default_term_in(env, SYSTEM_TERMINFO));
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave.try_clone()?));
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn()
}

/// Where ncurses looks for terminfo when nothing says otherwise.
const SYSTEM_TERMINFO: &[&str] = &[
    "/etc/terminfo",
    "/lib/terminfo",
    "/usr/share/terminfo",
    "/usr/lib/terminfo",
];

/// The TERM for a session whose env names none: Ghostty's own where this
/// machine has its terminfo (the app passes TERM and TERMINFO itself), else
/// `xterm-256color`, as Ghostty's ssh integration falls back: a Linux box
/// has no xterm-ghostty entry, and `clear`, vim or less then refuse to run.
/// Looks where ncurses does: `$TERMINFO`, `~/.terminfo`, `$TERMINFO_DIRS`,
/// then `system`, each from the session's env before the holder's own.
fn default_term_in<P: AsRef<Path>>(env: &[(String, String)], system: &[P]) -> &'static str {
    let var = |key: &str| {
        env.iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var(key).ok())
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    dirs.extend(var("TERMINFO").map(PathBuf::from));
    dirs.extend(var("HOME").map(|h| Path::new(&h).join(".terminfo")));
    if let Some(list) = var("TERMINFO_DIRS") {
        dirs.extend(list.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    }
    dirs.extend(system.iter().map(|d| d.as_ref().to_path_buf()));
    let name = "xterm-ghostty";
    // By first letter (Linux) or its hex code (macOS).
    let found = dirs
        .iter()
        .any(|d| d.join("x").join(name).exists() || d.join("78").join(name).exists());
    if found { name } else { "xterm-256color" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn entry(dir: &Path, sub: &str) {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
        std::fs::write(dir.join(sub).join("xterm-ghostty"), b"").unwrap();
    }

    // A Linux box has no terminfo for xterm-ghostty unless someone put it
    // there: `clear`, vim and less then fail with "unknown terminal type".
    #[test]
    fn a_machine_without_ghosttys_terminfo_gets_xterm_256color() {
        let empty = tempfile::tempdir().unwrap();
        let e = empty.path().display().to_string();
        let env = env(&[("TERMINFO", &e), ("HOME", &e), ("TERMINFO_DIRS", &e)]);
        assert_eq!(default_term_in(&env, &[empty.path()]), "xterm-256color");
    }

    #[test]
    fn ghosttys_terminfo_is_found_where_ncurses_looks() {
        let system = tempfile::tempdir().unwrap();
        let empty = tempfile::tempdir().unwrap();
        let e = empty.path().display().to_string();
        // Every key set, so the test's own TERMINFO (a Zetty pane's) is never read.
        let none = env(&[("HOME", &e), ("TERMINFO", &e), ("TERMINFO_DIRS", &e)]);
        // A system directory, by first letter (Linux) or its hex (macOS).
        entry(system.path(), "x");
        assert_eq!(default_term_in(&none, &[system.path()]), "xterm-ghostty");
        let hashed = tempfile::tempdir().unwrap();
        entry(hashed.path(), "78");
        assert_eq!(default_term_in(&none, &[hashed.path()]), "xterm-ghostty");
        // $TERMINFO, ~/.terminfo and $TERMINFO_DIRS, from the session's env.
        for key in ["TERMINFO", "TERMINFO_DIRS"] {
            let dir = tempfile::tempdir().unwrap();
            entry(dir.path(), "x");
            let d = dir.path().display().to_string();
            let mut env = env(&[("HOME", &e), ("TERMINFO", &e), ("TERMINFO_DIRS", &e)]);
            env.push((key.to_owned(), d.clone()));
            assert_eq!(
                default_term_in(&env, &[empty.path()]),
                "xterm-ghostty",
                "{key}"
            );
        }
        let home = tempfile::tempdir().unwrap();
        entry(&home.path().join(".terminfo"), "x");
        let h = home.path().display().to_string();
        assert_eq!(
            default_term_in(
                &env(&[("HOME", &h), ("TERMINFO", &e), ("TERMINFO_DIRS", &e)]),
                &[empty.path()]
            ),
            "xterm-ghostty"
        );
    }
}
