//! A zettyd for the CLI's tests, and helpers.
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use zetty_proto::SessionInfo;

pub const CLI: &str = env!("CARGO_BIN_EXE_zetty-rs");

/// zettyd and zetty-holder, built beside this test's own binaries if missing.
pub fn sibling(name: &str) -> PathBuf {
    let exe = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(name);
    if !exe.exists() {
        let pkg = if name == "zettyd" { "zettyd" } else { name };
        assert!(
            Command::new(env!("CARGO"))
                .args(["build", "-q", "-p", pkg])
                .status()
                .unwrap()
                .success()
        );
    }
    exe
}

pub struct Server {
    pub child: Child,
    pub dir: tempfile::TempDir,
}

impl Server {
    pub fn start() -> Server {
        Server::start_env(&[])
    }

    pub fn start_env(env: &[(&str, &str)]) -> Server {
        let dir = private_dir("zc");
        let child = Command::new(sibling("zettyd"))
            .args(["serve", "--holder"])
            .arg(sibling("zetty-holder"))
            .env("ZETTY_SERVER_DIR", dir.path())
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let s = Server { child, dir };
        let deadline = Instant::now() + Duration::from_secs(5);
        // The socket file appears at bind, a moment before zettyd listens:
        // wait for a connection, not the file.
        let sock = s.dir.path().join("zettyd.sock");
        while std::os::unix::net::UnixStream::connect(&sock).is_err() {
            assert!(Instant::now() < deadline, "zettyd did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        s
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.path().join("zettyd.sock")
    }

    pub fn cli(&self) -> Command {
        let mut c = Command::new(CLI);
        c.env("ZETTY_SERVER_DIR", self.dir.path());
        c
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.cli().args(args).output().unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Ok(entries) = std::fs::read_dir(self.dir.path().join("holders")) {
            for e in entries.flatten() {
                if let Ok(info) = serde_json::from_slice::<SessionInfo>(
                    &std::fs::read(e.path()).unwrap_or_default(),
                ) {
                    unsafe {
                        libc::kill(-info.child_pid, libc::SIGKILL);
                        libc::kill(info.holder_pid, libc::SIGKILL);
                    }
                }
            }
        }
    }
}

/// A private temp dir under /tmp (short enough for socket paths). A umask of
/// 002, Ubuntu's, leaves a new dir group-writable, which zettyd refuses.
pub fn private_dir(prefix: &str) -> tempfile::TempDir {
    let d = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::set_permissions(
        d.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    d
}

pub fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn ok(o: Output) -> String {
    assert!(
        o.status.success(),
        "failed ({:?}): {}",
        o.status,
        String::from_utf8_lossy(&o.stderr)
    );
    stdout(&o)
}
