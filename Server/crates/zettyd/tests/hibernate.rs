//! Hibernate keeps an agent's conversation; `Wake` resumes it, starts the
//! harness afresh, or starts nothing.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Server, fake_harness_rc, private_dir, server_dir};
use serde_json::{Value, json};
use zetty_agent_core::records::{HandoffRecord, RecordStore};
use zetty_model::agents::Harness;
use zetty_proto::{ErrorCode, Frame, Msg};
use zettyd::client::Conn;

fn edit(conn: &mut Conn, e: Value) -> Value {
    match conn.request(Msg::Edit { edit: e.clone() }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

struct Setup {
    s: Server,
    c: Conn,
    project: String,
    pane: String,
    session: String,
    home: tempfile::TempDir,
}

/// A server whose panes run the fake harness, probing every second, with
/// the fake claude running in its one pane and reporting conversation conv-1.
fn agent_pane(dir: &Path) -> Setup {
    agent_pane_rc(dir, None)
}

/// `agent_pane`, its shell running `rc` as it starts.
fn agent_pane_rc(dir: &Path, rc: Option<&str>) -> Setup {
    let shell = fake_harness_rc(dir, false, rc);
    let home = private_dir("zh");
    let s = Server::start_env(
        dir,
        &[
            ("SHELL", shell.as_str()),
            ("ZETTY_PROBE_SECS", "1"),
            ("HOME", home.path().to_str().unwrap()),
        ],
    );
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
    let mut x = Setup {
        s,
        c,
        project,
        pane,
        session,
        home,
    };
    type_into(&x.s, &x.session, "claude\r");
    wait_for_screen(&mut x.c, &x.session, "fake-claude args=", 1);
    report(&mut x.c, &x.pane, "running");
    wait_for("the conversation to be kept", || {
        saved_agent(&mut x.c, &x.pane).is_some()
    });
    x
}

fn report(c: &mut Conn, pane: &str, state: &str) {
    let report = json!({"pane": pane, "harness": "claude", "state": state, "at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64(),
                        "session": "conv-1", "cwd": "/tmp", "config": ""});
    assert!(matches!(
        c.request(Msg::AgentReport { report }).unwrap(),
        Msg::Reported
    ));
}

fn saved_agent(c: &mut Conn, pane: &str) -> Option<Value> {
    match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => {
            let ws: zetty_model::Workspace = serde_json::from_value(workspace).unwrap();
            let id = ws
                .panes()
                .find(|(_, _, p)| p.id.to_string() == pane)
                .unwrap()
                .2
                .agent
                .clone();
            id.map(|a| serde_json::to_value(a).unwrap())
        }
        other => panic!("{other:?}"),
    }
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

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn wait_for_screen(c: &mut Conn, session: &str, what: &str, times: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while screen(c, session).matches(what).count() < times {
        assert!(
            Instant::now() < deadline,
            "never saw {what:?}: {}",
            screen(c, session)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Hibernates the project as a hibernate with handoffs leaves it (W1: a
/// pane wakes its agent only from a record), with the end the killed
/// agent's hook reports arriving after, and a few probe rounds passing
/// while it sleeps.
fn hibernate(x: &mut Setup) {
    let transcript = x.home.path().join(".claude/projects/-tmp/conv-1.jsonl");
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "{\"type\":\"user\"}\n").unwrap();
    let store = RecordStore {
        dir: x.s.dir.join("state/handoffs"),
    };
    store
        .save(&HandoffRecord {
            surface: x.pane.clone(),
            agent: Harness::Claude,
            session_id: "conv-1".into(),
            cwd: Some("/tmp".into()),
            account_id: None,
            config: None,
            requested_at: 1.0,
            project: Some(x.project.clone()),
            title: None,
            wake: None,
        })
        .unwrap();
    edit(
        &mut x.c,
        json!({"type": "set_hibernated", "project": x.project, "hibernated": true}),
    );
    report(&mut x.c, &x.pane, "ended");
    std::thread::sleep(Duration::from_millis(3500));
    assert!(
        saved_agent(&mut x.c, &x.pane).is_some(),
        "hibernate forgot the conversation"
    );
}

fn wake(x: &mut Setup, mode: &str) -> Msg {
    x.c.request(Msg::Wake {
        project: x.project.clone(),
        mode: mode.into(),
    })
    .unwrap()
}

#[test]
fn wake_resumes_an_agent() {
    let dir = server_dir();
    let mut x = agent_pane(dir.path());
    hibernate(&mut x);
    assert!(matches!(wake(&mut x, "resume"), Msg::Woke { agents: 1 }));
    wait_for_screen(&mut x.c, &x.session, "fake-claude args=--resume conv-1", 1);
    // Still kept once the resumed agent is running again.
    std::thread::sleep(Duration::from_millis(3500));
    assert!(saved_agent(&mut x.c, &x.pane).is_some());
}

/// A shell slow to start keeps the woken pane a shell for several probes
/// before the resume line can be typed: the conversation is not taken for
/// ended meanwhile.
#[test]
fn wake_keeps_the_conversation_through_a_slow_shell() {
    let dir = server_dir();
    let mut x = agent_pane_rc(dir.path(), Some("sleep 4"));
    hibernate(&mut x);
    assert!(matches!(wake(&mut x, "resume"), Msg::Woke { agents: 1 }));
    wait_for_screen(&mut x.c, &x.session, "fake-claude args=--resume conv-1", 1);
    assert!(
        saved_agent(&mut x.c, &x.pane).is_some(),
        "the probe took the slow shell for the agent's end"
    );
}

#[test]
fn wake_fresh_starts_the_harness_without_resuming() {
    let dir = server_dir();
    let mut x = agent_pane(dir.path());
    hibernate(&mut x);
    assert!(matches!(wake(&mut x, "fresh"), Msg::Woke { agents: 1 }));
    wait_for_screen(&mut x.c, &x.session, "fake-claude args= cfg=unset.", 1);
    assert!(!screen(&mut x.c, &x.session).contains("--resume"));
}

#[test]
fn wake_shell_starts_no_agent() {
    let dir = server_dir();
    let mut x = agent_pane(dir.path());
    hibernate(&mut x);
    assert!(matches!(wake(&mut x, "shell"), Msg::Woke { agents: 0 }));
    std::thread::sleep(Duration::from_secs(5));
    assert!(!screen(&mut x.c, &x.session).contains("fake-claude"));
    assert!(
        saved_agent(&mut x.c, &x.pane).is_none(),
        "--shell forgets the conversation"
    );
}

#[test]
fn wake_refuses_a_bad_mode_and_an_awake_project() {
    let dir = server_dir();
    let mut x = agent_pane(dir.path());
    match wake(&mut x, "resume") {
        Msg::Error { code, message } => {
            assert_eq!(code, ErrorCode::Unsupported);
            assert!(message.contains("not hibernated"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    hibernate(&mut x);
    assert!(matches!(wake(&mut x, "later"), Msg::Error { .. }));
}

#[test]
fn restart_agent_refuses_a_running_turn() {
    let dir = server_dir();
    let mut x = agent_pane(dir.path());
    match x
        .c
        .request(Msg::RestartAgent {
            pane: x.pane.clone(),
            force: false,
            keep_input: true,
        })
        .unwrap()
    {
        Msg::Error { code, message } => {
            assert_eq!(code, ErrorCode::Refused);
            assert_eq!(
                message,
                format!(
                    "the agent in pane {} is running a turn — pass --force to restart it anyway",
                    &x.pane[..8]
                )
            );
        }
        other => panic!("{other:?}"),
    }
    // A question waiting is not refused by its status, as in the app: the
    // restart reads the box and ends before sending anything when the
    // question is on it (`restart_refuses_a_draft_without_force`).
    report(&mut x.c, &x.pane, "idle");
    assert!(matches!(
        x.c.request(Msg::RestartAgent {
            pane: x.pane.clone(),
            force: false,
            keep_input: true
        })
        .unwrap(),
        Msg::Restarted
    ));
    wait_for_screen(&mut x.c, &x.session, "fake-claude args=--resume conv-1", 1);
}

// B13: the app's Home is never put away.
#[test]
fn home_is_never_hibernated() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let id = zetty_model::Id::random().to_string();
    edit(
        &mut c,
        json!({"type": "import_project", "project": {"id": id, "name": "Home", "root": "/tmp", "home": true}}),
    );
    match c
        .request(Msg::Hibernate {
            project: id,
            handoff: true,
            own: None,
        })
        .unwrap()
    {
        Msg::Error { message, .. } => assert_eq!(message, "Home can't be hibernated"),
        other => panic!("{other:?}"),
    }
}
