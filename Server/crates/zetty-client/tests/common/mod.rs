//! A zettyd for the client library's tests, and helpers.
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use zetty_proto::SessionInfo;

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

/// What a real server or the pane these tests run in may have set, kept
/// from a test's zettyd: the state folder would load the real workspace
/// and start its panes, and the test hooks change how it behaves. A test
/// that wants one sets it again.
pub const NOT_INHERITED: [&str; 5] = [
    "ZETTY_STATE_DIR",
    "ZETTY_BOOT_ID",
    "ZETTY_CHECKPOINT_SECS",
    "ZETTY_OWNER_GRACE_SECS",
    "ZETTY_PROBE_SECS",
];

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
        // Never the real home: hibernate reads agents' transcripts there.
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let mut cmd = Command::new(sibling("zettyd"));
        cmd.args(["serve", "--holder"])
            .arg(sibling("zetty-holder"))
            .env("ZETTY_SERVER_DIR", dir.path())
            .env("HOME", &home)
            // The host's own Zetty (these tests may run in one of its panes).
            .env_remove("ZETTY_BIN")
            .env_remove("CLAUDE_CODE_PLUGIN_DIRS");
        for key in NOT_INHERITED {
            cmd.env_remove(key);
        }
        let child = cmd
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

pub fn cstr(s: &str) -> std::ffi::CString {
    std::ffi::CString::new(s).unwrap()
}

/// A string the library returned, freed.
pub fn take(p: *mut std::ffi::c_char) -> String {
    assert!(!p.is_null(), "the library returned NULL");
    let s = unsafe { std::ffi::CStr::from_ptr(p) }
        .to_string_lossy()
        .into_owned();
    unsafe { zetty_client::zc_string_free(p) };
    s
}

/// A connection to `s`, or the error it gave.
pub fn connect(socket: &std::path::Path) -> Result<*mut zetty_client::ZcConn, String> {
    let mut err = std::ptr::null_mut();
    let path = cstr(&socket.display().to_string());
    let c = unsafe { zetty_client::zc_connect(path.as_ptr(), cstr("test").as_ptr(), &mut err) };
    if c.is_null() { Err(take(err)) } else { Ok(c) }
}

/// One request as JSON, the reply parsed, or the error.
pub fn request(c: *mut zetty_client::ZcConn, json: &str) -> Result<serde_json::Value, String> {
    let mut err = std::ptr::null_mut();
    let r = unsafe { zetty_client::zc_request(c, cstr(json).as_ptr(), &mut err) };
    if r.is_null() {
        Err(take(err))
    } else {
        Ok(serde_json::from_str(&take(r)).unwrap())
    }
}
