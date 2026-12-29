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

/// How a test's zettyd is started: in `dir`, with `home` for HOME, and
/// `env` on top.
pub fn zettyd_command(
    dir: &std::path::Path,
    home: &std::path::Path,
    env: &[(&str, &str)],
) -> Command {
    let mut c = Command::new(sibling("zettyd"));
    c.args(["serve", "--holder"])
        .arg(sibling("zetty-holder"))
        .env("ZETTY_SERVER_DIR", dir)
        .env("HOME", home)
        // The test home's config file, never the user's.
        .env("ZETTY_CONFIG_FILE", home.join(".config/zetty/config"))
        .env("ZETTY_APP_SUPPORT_DIR", home.join("app-support"))
        .env_remove("XDG_CONFIG_HOME")
        // The host's own Zetty (these tests may run in one of its panes).
        .env_remove("ZETTY_BIN")
        .env_remove("CLAUDE_CODE_PLUGIN_DIRS");
    for key in NOT_INHERITED {
        c.env_remove(key);
    }
    c.envs(env.iter().copied());
    c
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
        // Never the real home: hibernate reads agents' transcripts there.
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let child = zettyd_command(dir.path(), &home, env)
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
        // This test's server, and no pane of the one these tests run in.
        c.env("ZETTY_SERVER_DIR", self.dir.path())
            .env_remove("ZETTY_SERVER")
            .env_remove("ZETTY_PANE")
            // The test home's config and app files, never the user's.
            .env("ZETTY_CONFIG_FILE", self.config_file())
            .env("ZETTY_APP_SUPPORT_DIR", self.home().join("app-support"))
            .env_remove("XDG_CONFIG_HOME");
        c
    }

    /// The home this server and its CLI calls are given.
    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// The config file `config` reads and writes in tests.
    pub fn config_file(&self) -> PathBuf {
        self.home().join(".config/zetty/config")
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

/// An edit applied through the server's API.
pub fn edit(s: &Server, e: serde_json::Value) -> serde_json::Value {
    let mut c = zettyd::client::Conn::connect(&s.socket(), "test").unwrap();
    match c.request(zetty_proto::Msg::Edit { edit: e }).unwrap() {
        zetty_proto::Msg::Edited { applied, .. } => applied,
        other => panic!("{other:?}"),
    }
}

/// A project with one tab, made through the server's edit API.
pub fn project(s: &Server, name: &str) -> String {
    let edit = |e: serde_json::Value| {
        let mut c = zettyd::client::Conn::connect(&s.socket(), "test").unwrap();
        match c.request(zetty_proto::Msg::Edit { edit: e }).unwrap() {
            zetty_proto::Msg::Edited { applied, .. } => applied,
            other => panic!("{other:?}"),
        }
    };
    let a = edit(
        serde_json::json!({"type": "new_project", "name": name, "root": "/tmp", "preserve": true}),
    );
    let p = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        serde_json::json!({"type": "new_tab", "project": p, "cwd": "/tmp", "owner": "server"}),
    );
    a["created"][0]["id"].as_str().unwrap().to_owned()
}

/// A server whose panes run a plain `sh`, so nothing a login shell prints
/// gets in the way.
pub fn plain() -> Server {
    Server::start_env(&[("SHELL", "/bin/sh"), ("PS1", "$ ")])
}

/// Waits until a new pane's shell has drawn its prompt. Before that its
/// login profile may be running something (Ubuntu's runs `locale`), and a
/// close or hibernate would count the pane as busy.
pub fn prompt_drawn(s: &Server, pane: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while stdout(&s.run(&["capture", "--pane", &pane[..8]]))
        .trim()
        .is_empty()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "pane {pane} drew nothing"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Waits for the pane's screen to hold a line equal to `line`.
pub fn screen_shows(s: &Server, pane: &str, line: &str) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let shown = stdout(&s.run(&["capture", "--pane", &pane[..8]]));
        if shown.lines().any(|l| l.trim_end() == line) {
            return shown;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no line {line:?} in:\n{shown}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Two servers on the stand-in tailnet; `two` is offline when asked.
pub fn tailnet_pair(
    one_env: &[(&str, &str)],
    two_online: bool,
) -> (tempfile::TempDir, Server, Server) {
    let net = private_dir("zn");
    let node = |host: &str, online: bool| {
        serde_json::json!({"stable_id": host, "host_name": host, "dns_name": "", "os": "linux",
                           "user_id": 7, "tags": [], "addresses": [], "online": online})
    };
    let whois = serde_json::json!({"192.0.2.10": node("zetty-one", true), "192.0.2.11": node("zetty-two", two_online)});
    std::fs::write(net.path().join("whois.json"), whois.to_string()).unwrap();
    let n = net.path().display().to_string();
    let mut env = vec![
        ("ZETTY_TEST_TAILNET", n.as_str()),
        ("ZETTY_TEST_TAILNET_ME", "192.0.2.10"),
    ];
    env.extend_from_slice(one_env);
    let one = Server::start_env(&env);
    let two = Server::start_env(&[
        ("ZETTY_TEST_TAILNET", n.as_str()),
        ("ZETTY_TEST_TAILNET_ME", "192.0.2.11"),
    ]);
    while !net.path().join("192.0.2.11-47392.sock").exists() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    (net, one, two)
}
