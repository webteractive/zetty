#![allow(dead_code)]

use std::ffi::OsString;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use std::sync::OnceLock;
use std::time::Duration;
use zettyd::client::Conn;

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
            Some(Frame::Control(Msg::InfoReply(i))) => return *i,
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

const ZETTYD: &str = env!("CARGO_BIN_EXE_zettyd");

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

/// A short server directory: macOS's temp dir is too deep for socket paths.
pub fn server_dir() -> tempfile::TempDir {
    private_dir("zt")
}

pub struct Server {
    pub child: Child,
    pub dir: PathBuf,
}

impl Server {
    pub fn start(dir: &Path) -> Server {
        Server::start_env(dir, &[])
    }

    pub fn start_env(dir: &Path, env: &[(&str, &str)]) -> Server {
        let child = Command::new(ZETTYD)
            .args(["serve", "--holder"])
            .arg(holder_exe())
            .env("ZETTY_SERVER_DIR", dir)
            // Pane sessions run $SHELL -l: keep the user's shell setup out.
            .env("SHELL", "/bin/sh")
            .env_remove("ZETTY_STATE_DIR")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let s = Server {
            child,
            dir: dir.to_owned(),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Err(e) = Conn::connect(&s.socket(), "test") {
            assert!(
                Instant::now() < deadline,
                "zettyd did not start listening: {e}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        s
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.join("zettyd.sock")
    }

    pub fn conn(&self) -> Conn {
        Conn::connect(&self.socket(), "test").unwrap()
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill();
        // Holders outlive the supervisor by design; end this test's ones.
        if let Ok(entries) = std::fs::read_dir(self.dir.join("holders")) {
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

/// Makes `rel` under `dir` the way zettyd would: private, whatever the umask
/// (Ubuntu's leaves new directories group-writable, which zettyd refuses).
pub fn private_dirs(dir: &Path, rel: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let target = dir.join(rel);
    std::fs::create_dir_all(&target).unwrap();
    let mut p = target.clone();
    while p != dir {
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        p.pop();
    }
    target
}

/// A shell whose PATH starts with a fake `claude` that prints how it was
/// called and waits (ending on SIGTERM unless `ignores_term`), so no real harness ever runs in a test. It skips login
/// profiles (macOS's path_helper would put system folders first).
pub fn fake_harness(dir: &Path, ignores_term: bool) -> String {
    use std::os::unix::fs::PermissionsExt;
    let bin = private_dirs(dir, "fakebin");
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        format!(
            "#!/bin/sh\n{}echo \"fake-claude args=$* cfg=${{CLAUDE_CONFIG_DIR-unset}}.\"\nexec sleep 30\n",
            if ignores_term { "trap '' TERM\n" } else { "" }
        ),
    )
    .unwrap();
    let shell = bin.join("shell");
    std::fs::write(
        &shell,
        format!(
            "#!/bin/sh\nPATH='{}':$PATH\nexport PATH\nexec /bin/sh -i\n",
            bin.display()
        ),
    )
    .unwrap();
    for f in [&claude, &shell] {
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    shell.display().to_string()
}
