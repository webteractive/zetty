mod common;

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use common::{Server, private_dirs, server_dir};
use serde_json::json;
use zetty_proto::{Frame, Msg, SUPPORTED, read_frame, write_frame};

const ZETTYD: &str = env!("CARGO_BIN_EXE_zettyd");

struct Relay {
    child: Child,
    to: Option<ChildStdin>,
    from: Option<ChildStdout>,
}

impl Relay {
    fn start(dir: &std::path::Path) -> Relay {
        let mut child = Command::new(ZETTYD)
            .arg("relay")
            .env("ZETTY_SERVER_DIR", dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (to, from) = (child.stdin.take(), child.stdout.take());
        Relay { child, to, from }
    }

    fn send(&mut self, f: Frame) {
        let to = self.to.as_mut().unwrap();
        // A relay that refused has closed its input: the test reads why.
        let _ = write_frame(to, &f).and_then(|()| to.flush());
    }

    fn recv(&mut self) -> Frame {
        read_frame(self.from.as_mut().unwrap())
            .unwrap()
            .expect("the relay closed")
    }

    fn request(&mut self, m: Msg) -> Msg {
        self.send(Frame::Control(m));
        loop {
            if let Frame::Control(m) = self.recv() {
                return m;
            }
        }
    }

    fn hello(&mut self) {
        let hello = Msg::Hello {
            min: *SUPPORTED.start(),
            max: *SUPPORTED.end(),
            client: "test".into(),
        };
        assert!(matches!(self.request(hello), Msg::Welcome { .. }));
    }

    /// Closes its input and waits for the relay to end: its status, what it
    /// said, and every byte it wrote out.
    fn finish(mut self, within: Duration) -> (i32, String, Vec<u8>) {
        drop(self.to.take());
        let mut from = self.from.take().unwrap();
        let out = std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = from.read_to_end(&mut out);
            out
        });
        let deadline = Instant::now() + within;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                let mut err = String::new();
                self.child
                    .stderr
                    .take()
                    .unwrap()
                    .read_to_string(&mut err)
                    .unwrap();
                return (status.code().unwrap_or(-1), err, out.join().unwrap());
            }
            assert!(Instant::now() < deadline, "the relay did not end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_relay_carries_a_whole_conversation() {
    let dir = server_dir();
    let _s = Server::start(dir.path());
    let mut r = Relay::start(dir.path());
    r.hello();
    let edit = |r: &mut Relay, e| match r.request(Msg::Edit { edit: e }) {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{other:?}"),
    };
    let a = edit(
        &mut r,
        json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        &mut r,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    let name = a["created"][0]["session"].as_str().unwrap().to_owned();
    assert!(matches!(r.request(Msg::Join { name }), Msg::Joined));
    r.hello();
    assert!(matches!(
        r.request(Msg::Attach {
            cols: 80,
            rows: 24,
            shown: true
        }),
        Msg::Attached { .. }
    ));
    r.send(Frame::Input(b"echo relayed-$((6*7))\r".to_vec()));
    let mut seen = String::new();
    while !seen.contains("relayed-42") {
        if let Frame::Output(b) = r.recv() {
            seen.push_str(&String::from_utf8_lossy(&b));
        }
    }
}

#[test]
fn a_relay_without_a_server_says_so() {
    let dir = server_dir();
    let r = Relay::start(dir.path());
    let (code, err, _) = r.finish(Duration::from_secs(3));
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("zettyd is not running"), "{err}");
    assert_eq!(err.trim().lines().count(), 1, "{err}");
}

#[test]
fn a_relay_refuses_a_socket_that_is_not_ours() {
    // The socket path is a link to a real server's socket: not this
    // directory's own, so nothing is forwarded.
    let real = server_dir();
    let _s = Server::start(real.path());
    let other = server_dir();
    let fake = private_dirs(other.path(), "srv");
    std::os::unix::fs::symlink(real.path().join("zettyd.sock"), fake.join("zettyd.sock")).unwrap();
    let mut r = Relay::start(&fake);
    r.send(Frame::Control(Msg::Hello {
        min: 1,
        max: 1,
        client: "test".into(),
    }));
    let (code, err, out) = r.finish(Duration::from_secs(3));
    assert_eq!(code, 1, "{err}");
    assert!(out.is_empty(), "something was forwarded: {out:?}");
    assert!(err.contains("zettyd.sock"), "{err}");
}

#[test]
fn a_relay_ends_when_its_client_does() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut r = Relay::start(dir.path());
    r.hello();
    let (code, err, _) = r.finish(Duration::from_secs(1));
    assert_eq!(code, 0, "{err}");
    assert!(matches!(
        s.conn().request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
}
