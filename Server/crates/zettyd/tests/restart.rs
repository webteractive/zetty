mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Server, fake_harness, server_dir};
use serde_json::{Value, json};
use zetty_proto::{ErrorCode, Frame, Msg};
use zettyd::client::Conn;

fn edit(conn: &mut Conn, e: Value) -> Value {
    match conn.request(Msg::Edit { edit: e.clone() }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

/// A server whose panes run the fake harness, and one pane: (pane, session).
fn server_with_pane(dir: &Path, ignores_term: bool) -> (Server, String, String) {
    let shell = fake_harness(dir, ignores_term);
    let s = Server::start_env(dir, &[("SHELL", shell.as_str())]);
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
    let p = &a["created"][0];
    let (pane, session) = (
        p["id"].as_str().unwrap().to_owned(),
        p["session"].as_str().unwrap().to_owned(),
    );
    (s, pane, session)
}

fn type_into(s: &Server, session: &str, text: &str) {
    let socket = match s
        .conn()
        .request(Msg::Resolve {
            name: session.into(),
        })
        .unwrap()
    {
        Msg::Resolved { socket } => socket,
        other => panic!("{other:?}"),
    };
    let mut h = Conn::connect(Path::new(&socket), "test").unwrap();
    h.send(&Frame::Input(text.as_bytes().to_vec())).unwrap();
}

fn screen(c: &mut Conn, session: &str) -> String {
    let to = Msg::To {
        name: session.into(),
        msg: Box::new(Msg::Capture { vt: false }),
    };
    match c.request(to).unwrap() {
        Msg::Captured { text } => text,
        other => panic!("{other:?}"),
    }
}

fn wait_for_screen(c: &mut Conn, session: &str, what: &str, times: usize) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while screen(c, session).matches(what).count() < times {
        assert!(
            Instant::now() < deadline,
            "never saw {what:?} {times}x: {}",
            screen(c, session)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Starts the fake agent in the pane and has it report its conversation.
fn run_agent(s: &Server, c: &mut Conn, pane: &str, session: &str) {
    type_into(s, session, "claude\r");
    wait_for_screen(c, session, "fake-claude args=", 1);
    let report = json!({"pane": pane, "harness": "claude", "state": "running", "at": 1.0,
                        "session": "conv-1", "cwd": "/tmp", "config": ""});
    assert!(matches!(
        c.request(Msg::AgentReport { report }).unwrap(),
        Msg::Reported
    ));
}

#[test]
fn restart_quits_and_resumes_the_same_conversation() {
    let dir = server_dir();
    let (s, pane, session) = server_with_pane(dir.path(), false);
    let mut c = s.conn();
    run_agent(&s, &mut c, &pane, &session);
    match c.request(Msg::RestartAgent { pane: pane.clone() }).unwrap() {
        Msg::Restarted => {}
        other => panic!("{other:?}"),
    }
    wait_for_screen(&mut c, &session, "fake-claude args=--resume conv-1", 1);
}

#[test]
fn an_agent_that_will_not_quit_is_left_alone() {
    let dir = server_dir();
    let (s, pane, session) = server_with_pane(dir.path(), true);
    let mut c = s.conn();
    run_agent(&s, &mut c, &pane, &session);
    match c.request(Msg::RestartAgent { pane }).unwrap() {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::Internal),
        other => panic!("{other:?}"),
    }
    std::thread::sleep(Duration::from_millis(500));
    let shown = screen(&mut c, &session);
    assert!(
        !shown.contains("--resume"),
        "a resume was typed over a live agent: {shown}"
    );
}

#[test]
fn restart_without_a_conversation_is_refused() {
    let dir = server_dir();
    let (s, pane, _) = server_with_pane(dir.path(), false);
    let mut c = s.conn();
    match c.request(Msg::RestartAgent { pane }).unwrap() {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::Unsupported),
        other => panic!("{other:?}"),
    }
    match c
        .request(Msg::RestartAgent {
            pane: "0123456789abcdef0123456789abcdef".into(),
        })
        .unwrap()
    {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
        other => panic!("{other:?}"),
    }
}
