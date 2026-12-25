mod common;

use std::time::{Duration, Instant};

use common::{Server, server_dir};
use serde_json::{Value, json};
use zetty_proto::{ErrorCode, Frame, Msg};
use zettyd::client::Conn;

fn edit(conn: &mut Conn, e: Value) -> Value {
    match conn.request(Msg::Edit { edit: e.clone() }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

/// A server with one pane: its session's name.
fn session(s: &Server) -> String {
    let mut c = s.conn();
    let a = edit(
        &mut c,
        json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        &mut c,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    a["created"][0]["session"].as_str().unwrap().to_owned()
}

/// Joins `name` through the supervisor and attaches: the holder's side.
fn join(s: &Server, name: &str) -> Conn {
    let mut c = s.conn();
    match c.request(Msg::Join { name: name.into() }).unwrap() {
        Msg::Joined => {}
        other => panic!("{other:?}"),
    }
    let mut h = Conn::over(c.into_stream(), "test", Duration::from_secs(5)).unwrap();
    match h
        .request(Msg::Attach {
            cols: 80,
            rows: 24,
            shown: true,
        })
        .unwrap()
    {
        Msg::Attached { .. } => {}
        other => panic!("{other:?}"),
    }
    h
}

fn read_until(h: &mut Conn, what: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = String::new();
    while !seen.contains(what) {
        assert!(Instant::now() < deadline, "never saw {what:?}: {seen}");
        if let Ok(Some(Frame::Output(bytes))) = h.recv() {
            seen.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    seen
}

/// Descriptors the server has open (its socket connections among them).
fn open_fds(pid: u32) -> usize {
    let out = std::process::Command::new("lsof")
        .args(["-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).lines().count()
}

#[test]
fn join_attaches_to_a_session_through_the_supervisor() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let name = session(&s);
    let mut h = join(&s, &name);
    h.send(&Frame::Input(b"echo joined-$((6*7))\r".to_vec()))
        .unwrap();
    read_until(&mut h, "joined-42");
}

#[test]
fn join_an_unknown_session_is_refused_and_the_connection_still_works() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    match c
        .request(Msg::Join {
            name: "nope".into(),
        })
        .unwrap()
    {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        c.request(Msg::GetWorkspace).unwrap(),
        Msg::WorkspaceState { .. }
    ));
}

#[test]
fn closing_a_joined_client_leaves_the_session_and_nothing_open() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let name = session(&s);
    let before = open_fds(s.pid());
    let mut h = join(&s, &name);
    h.send(&Frame::Input(b"echo first\r".to_vec())).unwrap();
    read_until(&mut h, "first");
    drop(h);
    let deadline = Instant::now() + Duration::from_secs(3);
    while open_fds(s.pid()) > before {
        assert!(
            Instant::now() < deadline,
            "the supervisor kept the pipe open"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut h = join(&s, &name);
    h.send(&Frame::Input(b"echo again\r".to_vec())).unwrap();
    read_until(&mut h, "again");
}
