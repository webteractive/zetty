#![allow(dead_code)]

use std::ffi::OsString;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use zetty_proto::{Frame, Msg, SessionInfo, read_frame, write_frame};

/// The zetty-holder binary from this workspace's build, built if missing
/// (`cargo test -p zettyd` alone does not build another package's binary).
pub fn holder_exe() -> PathBuf {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        let deps = std::env::current_exe().unwrap();
        let exe = deps
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("zetty-holder");
        if !exe.exists() {
            let ok = std::process::Command::new(env!("CARGO"))
                .args(["build", "-q", "-p", "zetty-holder"])
                .status()
                .unwrap()
                .success();
            assert!(
                ok && exe.exists(),
                "could not build zetty-holder at {}",
                exe.display()
            );
        }
        exe
    })
    .clone()
}

pub fn holder_args(dir: &Path, name: &str, script: &str) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec!["--dir".into(), dir.into(), "--name".into(), name.into()];
    for s in [
        "--cwd", "/tmp", "--cols", "80", "--rows", "24", "--", "/bin/sh", "-c", script,
    ] {
        a.push(s.into());
    }
    a
}

/// Asks a holder for its info over its socket.
pub fn info(dir: &Path, name: &str) -> SessionInfo {
    let mut s = UnixStream::connect(dir.join(format!("{name}.sock"))).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    for m in [
        Msg::Hello {
            min: 1,
            max: 1,
            client: "test".into(),
        },
        Msg::Info,
    ] {
        write_frame(&mut s, &Frame::Control(m)).unwrap();
    }
    loop {
        match read_frame(&mut s).unwrap() {
            Some(Frame::Control(Msg::InfoReply(i))) => return i,
            Some(_) => {}
            None => panic!("holder closed without answering"),
        }
    }
}

pub fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

pub fn kill(pid: i32) {
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
}
