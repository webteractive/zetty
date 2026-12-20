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
    run_harness(s, c, pane, session, "claude");
}

fn run_harness(s: &Server, c: &mut Conn, pane: &str, session: &str, harness: &str) {
    type_into(s, session, &format!("{harness}\r"));
    wait_for_screen(c, session, &format!("fake-{harness} args="), 1);
    report_agent(c, pane, harness);
}

fn report_agent(c: &mut Conn, pane: &str, harness: &str) {
    let report = json!({"pane": pane, "harness": harness, "state": "running", "at": 1.0,
                        "session": "conv-1", "cwd": "/tmp", "config": ""});
    assert!(matches!(
        c.request(Msg::AgentReport { report }).unwrap(),
        Msg::Reported
    ));
}

fn info(c: &mut Conn, session: &str) -> zetty_proto::SessionInfo {
    match c
        .request(Msg::To {
            name: session.into(),
            msg: Box::new(Msg::Info),
        })
        .unwrap()
    {
        Msg::InfoReply(i) => *i,
        other => panic!("{other:?}"),
    }
}

#[test]
fn restart_quits_and_resumes_the_same_conversation() {
    let dir = server_dir();
    let (s, pane, session) = server_with_pane(dir.path(), false);
    let mut c = s.conn();
    run_agent(&s, &mut c, &pane, &session);
    match c
        .request(Msg::RestartAgent {
            pane: pane.clone(),
            force: true,
        })
        .unwrap()
    {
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
    match c.request(Msg::RestartAgent { pane, force: true }).unwrap() {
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
    match c.request(Msg::RestartAgent { pane, force: true }).unwrap() {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::Unsupported),
        other => panic!("{other:?}"),
    }
    match c
        .request(Msg::RestartAgent {
            pane: "0123456789abcdef0123456789abcdef".into(),
            force: true,
        })
        .unwrap()
    {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
        other => panic!("{other:?}"),
    }
}

#[test]
fn restart_quits_and_resumes_codex() {
    let dir = server_dir();
    let (s, pane, session) = server_with_pane(dir.path(), false);
    let mut c = s.conn();
    run_harness(&s, &mut c, &pane, &session, "codex");
    match c.request(Msg::RestartAgent { pane, force: true }).unwrap() {
        Msg::Restarted => {}
        other => panic!("{other:?}: {}", screen(&mut c, &session)),
    }
    wait_for_screen(&mut c, &session, "fake-codex args=resume conv-1", 1);
}

#[test]
fn two_restarts_at_once_resume_once() {
    let dir = server_dir();
    let (s, pane, session) = server_with_pane(dir.path(), false);
    let mut c = s.conn();
    run_agent(&s, &mut c, &pane, &session);
    let (a, b) = std::thread::scope(|t| {
        let ask = || {
            let mut c = s.conn();
            let pane = pane.clone();
            move || c.request(Msg::RestartAgent { pane, force: true }).unwrap()
        };
        let a = t.spawn(ask());
        let b = t.spawn(ask());
        (a.join().unwrap(), b.join().unwrap())
    });
    let restarted = [&a, &b]
        .iter()
        .filter(|m| matches!(m, Msg::Restarted))
        .count();
    let busy = [&a, &b]
        .iter()
        .filter(|m| {
            matches!(
                m,
                Msg::Error {
                    code: ErrorCode::Exists,
                    ..
                }
            )
        })
        .count();
    assert_eq!((restarted, busy), (1, 1), "{a:?} / {b:?}");
    std::thread::sleep(Duration::from_millis(800));
    let shown = screen(&mut c, &session);
    assert_eq!(
        shown.matches("claude --resume").count(),
        1,
        "the resume line was typed twice: {shown}"
    );
}

#[test]
fn restart_leaves_another_program_alone() {
    let dir = server_dir();
    let (s, pane, session) = server_with_pane(dir.path(), false);
    let mut c = s.conn();
    // The agent's record outlives it (it died without a SessionEnd), and
    // the user is now running something else.
    report_agent(&mut c, &pane, "claude");
    type_into(&s, &session, "sleep 30\r");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let i = info(&mut c, &session);
        if i.foreground_pgid.is_some_and(|pg| pg != i.child_pid) {
            break;
        }
        assert!(Instant::now() < deadline, "sleep never came to the front");
        std::thread::sleep(Duration::from_millis(100));
    }
    let front = info(&mut c, &session).foreground_pgid;
    match c.request(Msg::RestartAgent { pane, force: true }).unwrap() {
        Msg::Error { .. } => {}
        other => panic!("restarted over another program: {other:?}"),
    }
    assert_eq!(
        info(&mut c, &session).foreground_pgid,
        front,
        "the program in front was signalled"
    );
    assert!(!screen(&mut c, &session).contains("--resume"));
}

#[test]
fn restart_types_nothing_into_an_old_holder() {
    let dir = server_dir();
    let (s, pane, session) = server_with_pane(dir.path(), false);
    let mut c = s.conn();
    report_agent(&mut c, &pane, "claude");
    let mut old = info(&mut c, &session);
    // Stopped, not killed: the session stays registered, as a live old holder's would.
    unsafe { libc::kill(old.holder_pid, libc::SIGSTOP) };
    // An older holder: a program in front, its name not sent.
    old.foreground_pgid = Some(old.child_pid + 1);
    old.foreground = None;
    let socket = zetty_proto::local::socket_path(&dir.path().join("holders"), &session);
    let fake = common::FakeHolder::start(&socket, old);
    match c.request(Msg::RestartAgent { pane, force: true }).unwrap() {
        Msg::Error { .. } => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(
        fake.typed(),
        "",
        "typed into a pane whose program it could not name"
    );
}

#[test]
fn a_half_typed_shell_line_is_cleared_before_the_resume() {
    // The agent is gone and the shell holds a line someone started typing:
    // the resume line must not be appended to it.
    let dir = server_dir();
    let (s, pane, session) = server_with_pane(dir.path(), false);
    let mut c = s.conn();
    report_agent(&mut c, &pane, "claude");
    type_into(&s, &session, "garbage");
    wait_for_screen(&mut c, &session, "garbage", 1);
    match c
        .request(Msg::RestartAgent {
            pane: pane.clone(),
            force: true,
        })
        .unwrap()
    {
        Msg::Restarted => {}
        other => panic!("{other:?}"),
    }
    wait_for_screen(&mut c, &session, "fake-claude args=--resume conv-1", 1);
}
