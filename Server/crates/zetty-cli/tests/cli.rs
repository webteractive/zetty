use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use zetty_proto::SessionInfo;

const CLI: &str = env!("CARGO_BIN_EXE_zetty-rs");

/// zettyd and zetty-holder, built beside this test's own binaries if missing.
fn sibling(name: &str) -> PathBuf {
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

struct Server {
    child: Child,
    dir: tempfile::TempDir,
}

impl Server {
    fn start() -> Server {
        let dir = private_dir("zc");
        let child = Command::new(sibling("zettyd"))
            .args(["serve", "--holder"])
            .arg(sibling("zetty-holder"))
            .env("ZETTY_SERVER_DIR", dir.path())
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

    fn cli(&self) -> Command {
        let mut c = Command::new(CLI);
        c.env("ZETTY_SERVER_DIR", self.dir.path());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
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
fn private_dir(prefix: &str) -> tempfile::TempDir {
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

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn ok(o: Output) -> String {
    assert!(
        o.status.success(),
        "failed ({:?}): {}",
        o.status,
        String::from_utf8_lossy(&o.stderr)
    );
    stdout(&o)
}

#[test]
fn new_then_list_json_shows_it() {
    let s = Server::start();
    assert_eq!(
        ok(s.run(&["new", "--name", "a", "--", "sh", "-c", "sleep 60"])).trim(),
        "a"
    );
    let v: serde_json::Value = serde_json::from_str(&ok(s.run(&["list", "--json"]))).unwrap();
    let sessions: Vec<SessionInfo> = serde_json::from_value(v["sessions"].clone()).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].name, "a");
    assert_eq!(sessions[0].command, ["sh", "-c", "sleep 60"]);
    let table = ok(s.run(&["list"]));
    assert!(table.lines().next().unwrap().starts_with("NAME"), "{table}");
    assert!(
        table.contains("sleep 60") && table.trim_end().ends_with("zetty-rs list --json"),
        "{table}"
    );
}

#[test]
fn empty_list_says_what_to_do() {
    let s = Server::start();
    assert!(ok(s.run(&["list"])).contains("zetty-rs new"));
}

#[test]
fn send_with_enter_reaches_the_program() {
    let s = Server::start();
    ok(s.run(&["new", "--name", "c", "--", "cat"]));
    ok(s.run(&["send", "c", "hello", "--enter"]));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let screen = ok(s.run(&["capture", "c"]));
        // Once echoed by the terminal, once written back by cat.
        if screen.matches("hello").count() >= 2 {
            break;
        }
        assert!(Instant::now() < deadline, "screen: {screen}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn read_until(master: &mut std::fs::File, what: &str, seen: &mut String) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut buf = [0u8; 4096];
    while !seen.contains(what) {
        assert!(
            Instant::now() < deadline,
            "never saw {what:?}; saw {seen:?}"
        );
        match master.read(&mut buf) {
            Ok(0) => panic!("pty closed; saw {seen:?}"),
            Ok(n) => seen.push_str(&String::from_utf8_lossy(&buf[..n])),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) => panic!("{e}; saw {seen:?}"),
        }
    }
}

#[test]
fn attach_streams_and_restores_the_terminal() {
    let s = Server::start();
    ok(s.run(&[
        "new",
        "--name",
        "t",
        "--",
        "sh",
        "-c",
        "sleep 1; for i in 1 2 3; do echo tick; sleep 0.3; done",
    ]));
    let pty = nix::pty::openpty(None, None).unwrap();
    let slave: OwnedFd = pty.slave;
    let before = nix::sys::termios::tcgetattr(&slave).unwrap();
    let mut child = s
        .cli()
        .args(["attach", "t"])
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave.try_clone().unwrap()))
        .spawn()
        .unwrap();
    let master_fd = pty.master;
    unsafe {
        let fl = libc::fcntl(master_fd.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(master_fd.as_raw_fd(), libc::F_SETFL, fl | libc::O_NONBLOCK);
    }
    let mut master = std::fs::File::from(master_fd);
    let mut seen = String::new();
    read_until(&mut master, "tick", &mut seen);
    read_until(&mut master, "ended: status 0", &mut seen);
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        assert!(Instant::now() < deadline, "attach did not exit");
        // Keep draining so attach never blocks writing to a full pty.
        let mut buf = [0u8; 4096];
        let _ = master.read(&mut buf);
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(0));
    let after = nix::sys::termios::tcgetattr(&slave).unwrap();
    // PENDIN is the tty driver's own note that input awaits reprinting.
    let pendin = nix::sys::termios::LocalFlags::PENDIN;
    assert_eq!(
        after.local_flags - pendin,
        before.local_flags - pendin,
        "terminal left in raw mode"
    );
    assert_eq!(
        after.input_flags, before.input_flags,
        "terminal left in raw mode"
    );
}

#[test]
fn exit_codes() {
    let s = Server::start();
    assert_eq!(s.run(&["capture", "nosuch"]).status.code(), Some(2));
    assert_eq!(s.run(&["kill", "nosuch"]).status.code(), Some(2));
    let empty = private_dir("zc");
    let o = Command::new(CLI)
        .arg("list")
        .env("ZETTY_SERVER_DIR", empty.path())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&o.stderr).contains("zettyd serve"));
}

#[test]
fn kill_ends_the_session() {
    let s = Server::start();
    ok(s.run(&["new", "--name", "k", "--", "sh", "-c", "sleep 60"]));
    ok(s.run(&["kill", "k"]));
    let v: serde_json::Value = serde_json::from_str(&ok(s.run(&["list", "--json"]))).unwrap();
    assert_eq!(v["sessions"].as_array().unwrap().len(), 0);
}

#[test]
fn version_flag_and_subcommand_agree() {
    let outs: Vec<String> = [&["--version"][..], &["-V"], &["version"]]
        .iter()
        .map(|a| ok(Command::new(CLI).args(*a).output().unwrap()))
        .collect();
    assert!(
        outs[0].starts_with(&format!("zetty-rs {}", env!("CARGO_PKG_VERSION"))),
        "{}",
        outs[0]
    );
    assert!(outs.iter().all(|o| o == &outs[0]), "{outs:?}");
}
