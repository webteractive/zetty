use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use zetty_proto::SessionInfo;

mod common;

use common::*;

#[test]
fn new_then_list_json_shows_it() {
    let s = Server::start();
    assert_eq!(
        ok(s.run(&[
            "session", "new", "--name", "a", "--", "sh", "-c", "sleep 60"
        ]))
        .trim(),
        "a"
    );
    let v: serde_json::Value =
        serde_json::from_str(&ok(s.run(&["session", "list", "--json"]))).unwrap();
    let sessions: Vec<SessionInfo> = serde_json::from_value(v["sessions"].clone()).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].name, "a");
    assert_eq!(sessions[0].command, ["sh", "-c", "sleep 60"]);
    let table = ok(s.run(&["session", "list"]));
    assert!(table.lines().next().unwrap().starts_with("NAME"), "{table}");
    assert!(
        table.contains("sleep 60") && table.trim_end().ends_with("zetty-rs session list --json"),
        "{table}"
    );
}

#[test]
fn empty_list_says_what_to_do() {
    let s = Server::start();
    assert!(ok(s.run(&["session", "list"])).contains("zetty-rs session new"));
}

#[test]
fn send_with_enter_reaches_the_program() {
    let s = Server::start();
    ok(s.run(&["session", "new", "--name", "c", "--", "cat"]));
    ok(s.run(&["session", "send", "c", "hello", "--enter"]));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let screen = ok(s.run(&["session", "capture", "c"]));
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
        "session",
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
        .args(["session", "attach", "t"])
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
    assert_eq!(
        s.run(&["session", "capture", "nosuch"]).status.code(),
        Some(2)
    );
    assert_eq!(s.run(&["session", "kill", "nosuch"]).status.code(), Some(2));
    let empty = private_dir("zc");
    let o = Command::new(CLI)
        .args(["session", "list"])
        .env("ZETTY_SERVER_DIR", empty.path())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&o.stderr).contains("zettyd serve"));
}

#[test]
fn kill_ends_the_session() {
    let s = Server::start();
    ok(s.run(&[
        "session", "new", "--name", "k", "--", "sh", "-c", "sleep 60",
    ]));
    ok(s.run(&["session", "kill", "k"]));
    let v: serde_json::Value =
        serde_json::from_str(&ok(s.run(&["session", "list", "--json"]))).unwrap();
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

/// A stand-in supervisor in `dir` that welcomes each client and answers
/// `List` (with no sessions) only after `delay`.
fn slow_supervisor(dir: &std::path::Path, delay: Duration) {
    use zetty_proto::{Frame, Msg, read_frame, write_frame};
    let listener = std::os::unix::net::UnixListener::bind(dir.join("zettyd.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { return };
            std::thread::spawn(move || {
                while let Ok(Some(Frame::Control(m))) = read_frame(&mut s) {
                    let reply = match m {
                        Msg::Hello { .. } => Msg::Welcome {
                            version: zetty_proto::PROTOCOL,
                            server: "slow".into(),
                        },
                        Msg::List => {
                            std::thread::sleep(delay);
                            Msg::Sessions { sessions: vec![] }
                        }
                        _ => continue,
                    };
                    if write_frame(&mut s, &Frame::Control(reply)).is_err() {
                        return;
                    }
                }
            });
        }
    });
}

#[test]
fn a_server_slower_than_ten_seconds_is_waited_for() {
    // Its edits start holders one after another, each given 5 s, and an
    // agent restart waits 8 s for the agent to quit: an answer may well
    // take longer than 10 s, and giving up early reports a failure for a
    // request that goes on to succeed.
    let dir = private_dir("zs");
    slow_supervisor(dir.path(), Duration::from_secs(12));
    let out = Command::new(CLI)
        .env("ZETTY_SERVER_DIR", dir.path())
        .args(["session", "list", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{:?}: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_relative_cwd_is_taken_from_where_the_command_runs() {
    let s = Server::start();
    let here = private_dir("zw");
    std::fs::create_dir(here.path().join("sub")).unwrap();
    let out = ok(s
        .cli()
        .current_dir(here.path())
        .args([
            "session", "new", "--name", "rel", "--cwd", "sub", "--json", "--", "sh", "-c",
            "sleep 60",
        ])
        .output()
        .unwrap());
    let info: SessionInfo = serde_json::from_str(&out).unwrap();
    assert_eq!(
        std::fs::canonicalize(&info.cwd).ok(),
        std::fs::canonicalize(here.path().join("sub")).ok(),
        "{}",
        info.cwd
    );
}

/// `zetty-rs session attach NAME` on a pty of its own: the child, the
/// pty's master (non-blocking), its slave, and the slave's settings before.
fn attach_on_a_pty(
    s: &Server,
    name: &str,
) -> (
    std::process::Child,
    std::fs::File,
    OwnedFd,
    nix::sys::termios::Termios,
) {
    attach_on_a_pty_with(s, name, &[])
}

fn attach_on_a_pty_with(
    s: &Server,
    name: &str,
    env: &[(&str, &str)],
) -> (
    std::process::Child,
    std::fs::File,
    OwnedFd,
    nix::sys::termios::Termios,
) {
    let pty = nix::pty::openpty(None, None).unwrap();
    let slave: OwnedFd = pty.slave;
    let before = nix::sys::termios::tcgetattr(&slave).unwrap();
    let child = s
        .cli()
        .args(["session", "attach", name])
        .envs(env.iter().copied())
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
    (child, std::fs::File::from(master_fd), slave, before)
}

/// Waits for the attach to exit, draining its pty meanwhile.
fn attach_exit(
    child: &mut std::process::Child,
    master: &mut std::fs::File,
    seen: &mut String,
) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(st) = child.try_wait().unwrap() {
            let mut buf = [0u8; 4096];
            while let Ok(n) = master.read(&mut buf) {
                if n == 0 {
                    break;
                }
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            return st;
        }
        assert!(Instant::now() < deadline, "attach did not exit");
        let mut buf = [0u8; 4096];
        if let Ok(n) = master.read(&mut buf) {
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn assert_not_raw(slave: &OwnedFd, before: &nix::sys::termios::Termios) {
    let after = nix::sys::termios::tcgetattr(slave).unwrap();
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
fn an_attach_whose_holder_vanishes_says_so_and_fails() {
    let s = Server::start();
    let out = ok(s.run(&[
        "session",
        "new",
        "--name",
        "v",
        "--json",
        "--",
        "sh",
        "-c",
        "echo attached-here; sleep 60",
    ]));
    let info: SessionInfo = serde_json::from_str(&out).unwrap();
    let (mut child, mut master, slave, before) = attach_on_a_pty(&s, "v");
    let mut seen = String::new();
    read_until(&mut master, "attached-here", &mut seen);
    // The connection ends with no Exited: the session did not end, the
    // link to it did.
    unsafe {
        libc::kill(info.holder_pid, libc::SIGKILL);
        libc::kill(-info.child_pid, libc::SIGKILL);
    }
    let status = attach_exit(&mut child, &mut master, &mut seen);
    let tail: String = seen
        .chars()
        .skip(seen.chars().count().saturating_sub(200))
        .collect();
    assert_eq!(status.code(), Some(1), "{tail:?}");
    assert!(seen.contains("was lost"), "{tail:?}");
    assert_not_raw(&slave, &before);
}

#[test]
fn an_attach_interrupted_from_outside_restores_the_terminal() {
    let s = Server::start();
    ok(s.run(&[
        "session",
        "new",
        "--name",
        "i",
        "--",
        "sh",
        "-c",
        "echo attached-here; sleep 60",
    ]));
    for sig in [libc::SIGINT, libc::SIGQUIT] {
        let (mut child, mut master, slave, before) = attach_on_a_pty(&s, "i");
        let mut seen = String::new();
        read_until(&mut master, "attached-here", &mut seen);
        unsafe { libc::kill(child.id() as i32, sig) };
        attach_exit(&mut child, &mut master, &mut seen);
        assert_not_raw(&slave, &before);
    }
}

fn sized(slave: &OwnedFd, cols: u16, rows: u16) {
    let ws = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: TIOCSWINSZ reads one winsize.
    unsafe { libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
}

fn size_of(s: &Server, name: &str) -> String {
    let list = ok(s.run(&["session", "list"]));
    list.lines()
        .find(|l| l.starts_with(name))
        .and_then(|l| l.split_whitespace().nth(2))
        .unwrap_or_default()
        .to_owned()
}

fn size_becomes(s: &Server, name: &str, want: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let size = size_of(s, name);
        if size == want {
            return;
        }
        assert!(Instant::now() < deadline, "size {size}, wanted {want}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

const MARK_SHARED: &str = "\x1b_zetty-shared\x1b\\";

#[test]
fn an_attach_told_its_view_is_hidden_stops_sizing_the_session() {
    // The Mac serving another Mac's view writes into its attach's input when
    // that view goes off screen and back: the session takes the smallest
    // size among the views shown, and the program never sees the markers.
    let s = Server::start();
    ok(s.run(&[
        "session",
        "new",
        "--name",
        "v",
        "--",
        "sh",
        "-c",
        "echo up-here; cat -v",
    ]));
    let (mut small, mut small_master, small_slave, _) =
        attach_on_a_pty_with(&s, "v", &[("ZETTY_MARK_SHARED", "1")]);
    sized(&small_slave, 60, 20);
    unsafe { libc::kill(small.id() as i32, libc::SIGWINCH) };
    let (mut big, mut big_master, big_slave, _) = attach_on_a_pty(&s, "v");
    sized(&big_slave, 100, 30);
    unsafe { libc::kill(big.id() as i32, libc::SIGWINCH) };
    let mut seen = String::new();
    // Asked to, an attach says its holder shares the size, so the Mac
    // serving another Mac's view drops the take-over.
    read_until(&mut small_master, "up-here", &mut seen);
    assert!(seen.contains(MARK_SHARED), "{seen:?}");
    seen.clear();
    read_until(&mut big_master, "up-here", &mut seen);
    assert!(
        !seen.contains(MARK_SHARED),
        "not asked, it says nothing: {seen:?}"
    );
    size_becomes(&s, "v", "60x20");
    small_master.write_all(b"\x1b_zetty-hidden\x1b\\").unwrap();
    size_becomes(&s, "v", "100x30");
    small_master.write_all(b"\x1b_zetty-shown\x1b\\").unwrap();
    size_becomes(&s, "v", "60x20");
    small_master.write_all(b"after\r").unwrap();
    read_until(&mut big_master, "after", &mut seen);
    assert!(
        !seen.contains("zetty-"),
        "a marker reached the program: {seen:?}"
    );
    for c in [&mut small, &mut big] {
        unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
    }
    attach_exit(&mut small, &mut small_master, &mut seen);
    attach_exit(&mut big, &mut big_master, &mut seen);
}

#[test]
fn a_reader_that_goes_away_ends_the_output_quietly() {
    // `zetty-rs capture | head -1`: head leaves, and the next write fails.
    let s = Server::start();
    ok(s.run(&[
        "session",
        "new",
        "--name",
        "p",
        "--",
        "sh",
        "-c",
        "seq 1 2000; sleep 60",
    ]));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ok(s.run(&["session", "capture", "p"])).contains("2000") {
        assert!(Instant::now() < deadline, "no output");
        std::thread::sleep(Duration::from_millis(50));
    }
    let (read_end, write_end): (OwnedFd, OwnedFd) = nix::unistd::pipe().unwrap();
    drop(read_end);
    let out = s
        .cli()
        .args(["session", "capture", "p"])
        .stdout(Stdio::from(write_end))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert_eq!(out.status.code(), Some(0), "{stderr}");
}

#[test]
fn a_test_server_takes_nothing_of_a_real_one_from_the_environment() {
    // These tests may run in a pane of a real server: its state folder
    // would load the real workspace and start its panes, and the test
    // hooks would change how the test server behaves.
    let cmd = zettyd_command(
        std::path::Path::new("/tmp/x"),
        std::path::Path::new("/tmp/h"),
        &[],
    );
    let removed: Vec<String> = cmd
        .get_envs()
        .filter(|(_, v)| v.is_none())
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    for key in [
        "ZETTY_STATE_DIR",
        "ZETTY_BOOT_ID",
        "ZETTY_CHECKPOINT_SECS",
        "ZETTY_OWNER_GRACE_SECS",
        "ZETTY_PROBE_SECS",
    ] {
        assert!(
            removed.iter().any(|k| k == key),
            "{key} reaches the test server"
        );
    }
}

/// A server built before a request existed (before phase 5 an unknown
/// request ended its reader) closes the connection without answering.
#[test]
fn a_server_that_closes_without_answering_is_said_to_be_old() {
    use zetty_proto::{Frame, Msg, read_frame, write_frame};
    let dir = private_dir("zo");
    let listener = std::os::unix::net::UnixListener::bind(dir.path().join("zettyd.sock")).unwrap();
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let Ok(Some(Frame::Control(Msg::Hello { max, .. }))) = read_frame(&mut s) else {
            panic!("no hello");
        };
        write_frame(
            &mut s,
            &Frame::Control(Msg::Welcome {
                version: max,
                server: "zettyd 0.0.1".to_owned(),
            }),
        )
        .unwrap();
        // The request it cannot read: it stops reading and hangs up.
        let _ = read_frame(&mut s);
    });
    let o = Command::new(CLI)
        .arg("status")
        .env("ZETTY_SERVER_DIR", dir.path())
        .env_remove("ZETTY_SERVER")
        .env_remove("ZETTY_PANE")
        .output()
        .unwrap();
    server.join().unwrap();
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("update zettyd"),
        "{o:?}"
    );
}
