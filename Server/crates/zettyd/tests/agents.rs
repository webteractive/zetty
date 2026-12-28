mod common;

use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{Server, server_dir};
use serde_json::{Value, json};
use zetty_proto::{ErrorCode, Frame, Msg};
use zettyd::client::Conn;

const FAST_PROBE: (&str, &str) = ("ZETTY_PROBE_SECS", "1");

fn edit(conn: &mut Conn, e: Value) -> Value {
    match conn.request(Msg::Edit { edit: e.clone() }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

/// A project with one tab: (pane id, session name).
fn pane(conn: &mut Conn) -> (String, String) {
    let a = edit(
        conn,
        json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        conn,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    let p = &a["created"][0];
    (
        p["id"].as_str().unwrap().to_owned(),
        p["session"].as_str().unwrap().to_owned(),
    )
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

fn report(pane: &str, state: &str) -> Msg {
    Msg::AgentReport {
        report: json!({"pane": pane, "harness": "claude", "state": state, "at": now(),
                       "session": "conv-1", "cwd": "/tmp", "config": ""}),
    }
}

fn send_report(conn: &mut Conn, pane: &str, state: &str) {
    match conn.request(report(pane, state)).unwrap() {
        Msg::Reported => {}
        other => panic!("{other:?}"),
    }
}

fn agent_state(conn: &mut Conn, pane: &str) -> Option<String> {
    match conn.request(Msg::GetAgents).unwrap() {
        Msg::Agents { agents } => agents[pane]["state"].as_str().map(str::to_owned),
        other => panic!("{other:?}"),
    }
}

/// Everything a subscriber is sent for `secs`, after its baseline.
fn subscriber(s: &Server) -> Conn {
    let mut c = s.conn();
    assert!(matches!(
        c.request(Msg::Subscribe).unwrap(),
        Msg::WorkspaceChanged { .. }
    ));
    c
}

fn drain(c: &mut Conn, secs: f64) -> Vec<Msg> {
    c.set_timeout(Some(Duration::from_millis(200))).unwrap();
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    let mut got = Vec::new();
    while Instant::now() < deadline {
        if let Ok(Some(Frame::Control(m))) = c.recv() {
            got.push(m);
        }
    }
    got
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

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_report_sets_the_status_and_subscribers_see_it() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let (pane, _) = pane(&mut c);
    let mut sub = subscriber(&s);
    send_report(&mut c, &pane, "running");
    let seen = drain(&mut sub, 1.0);
    assert!(
        seen.iter().any(|m| matches!(m, Msg::AgentStatus { pane: p, agent } if *p == pane && agent["state"] == "running")),
        "{seen:?}"
    );
    assert_eq!(agent_state(&mut c, &pane).as_deref(), Some("running"));
}

#[test]
fn reports_for_unknown_panes_are_refused() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    match c
        .request(report("0123456789abcdef0123456789abcdef", "running"))
        .unwrap()
    {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
        other => panic!("{other:?}"),
    }
    match c
        .request(Msg::AgentReport {
            report: json!({"pane": "nope"}),
        })
        .unwrap()
    {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::Unsupported),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_conversation_is_saved_once_not_per_report() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let (pane, _) = pane(&mut c);
    let mut sub = subscriber(&s);
    for state in ["running", "running", "idle", "running", "running", "idle"] {
        send_report(&mut c, &pane, state);
    }
    let saves = drain(&mut sub, 1.0)
        .into_iter()
        .filter(|m| matches!(m, Msg::WorkspaceChanged { .. }))
        .count();
    assert_eq!(saves, 1, "one save for one conversation");
    let saved = std::fs::read_to_string(dir.path().join("state/workspace.json")).unwrap();
    let ws: Value = serde_json::from_str(&saved).unwrap();
    let agent = &ws["projects"][0]["tabs"][0]["root"]["pane"]["agent"];
    assert_eq!(agent["session"], "conv-1", "{ws}");
    assert_eq!(agent["harness"], "claude");
}

#[test]
fn an_agent_that_left_the_foreground_ends_after_two_probes() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[FAST_PROBE]);
    let mut c = s.conn();
    let (pane, _) = pane(&mut c);
    // An idle shell is in front: the reported agent is not there.
    send_report(&mut c, &pane, "running");
    assert_eq!(agent_state(&mut c, &pane).as_deref(), Some("running"));
    // Ended clears the pane, as in the app's board.
    wait_for("the agent to end", 6, || {
        agent_state(&mut c, &pane).is_none()
    });
    // An ended agent is not resumed after a reboot: the workspace forgets it.
    wait_for("the saved conversation to go", 3, || {
        match c.request(Msg::GetWorkspace).unwrap() {
            Msg::WorkspaceState { workspace } => !workspace.to_string().contains("conv-1"),
            other => panic!("{other:?}"),
        }
    });
}

#[test]
fn an_agent_in_front_is_kept() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[FAST_PROBE]);
    let mut c = s.conn();
    let (pane, session) = pane(&mut c);
    type_into(&s, &session, "sleep 30\r");
    std::thread::sleep(Duration::from_millis(500));
    send_report(&mut c, &pane, "running");
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(agent_state(&mut c, &pane).as_deref(), Some("running"));
}

#[test]
fn statuses_are_pushed_only_when_they_change() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let (pane, _) = pane(&mut c);
    send_report(&mut c, &pane, "idle");
    std::thread::sleep(Duration::from_millis(300));
    let mut sub = subscriber(&s);
    for state in ["running", "running", "running", "idle"] {
        send_report(&mut c, &pane, state);
    }
    let pushed = drain(&mut sub, 1.0)
        .into_iter()
        .filter(|m| matches!(m, Msg::AgentStatus { .. }))
        .count();
    assert_eq!(pushed, 2);
}

fn report_conversation(c: &mut Conn, pane: &str) {
    let conv = json!({"pane": pane, "harness": "claude", "state": "running", "at": now(),
                      "session": "conv-1", "cwd": "/tmp", "config": ""});
    assert!(matches!(
        c.request(Msg::AgentReport { report: conv }).unwrap(),
        Msg::Reported
    ));
}

#[test]
fn an_old_holder_does_not_end_the_agent() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[FAST_PROBE]);
    let mut c = s.conn();
    let (pane, session) = pane(&mut c);
    report_conversation(&mut c, &pane);
    let mut old = match c
        .request(Msg::To {
            name: session.clone(),
            msg: Box::new(Msg::Info),
        })
        .unwrap()
    {
        Msg::InfoReply(i) => *i,
        other => panic!("{other:?}"),
    };
    // Stopped, not killed: the session stays registered, as a live old holder's would.
    unsafe { libc::kill(old.holder_pid, libc::SIGSTOP) };
    // An older holder: a program in front, its name not sent.
    old.foreground_pgid = Some(old.child_pid + 1);
    old.foreground = None;
    let socket = zetty_proto::local::socket_path(&dir.path().join("holders"), &session);
    let _fake = common::FakeHolder::start(&socket, old);
    std::thread::sleep(Duration::from_millis(3500));
    assert_eq!(agent_state(&mut c, &pane).as_deref(), Some("running"));
}

#[test]
fn a_reported_end_is_forgotten_once_the_shell_is_back() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[FAST_PROBE]);
    let mut c = s.conn();
    let (pane, _) = pane(&mut c);
    report_conversation(&mut c, &pane);
    send_report(&mut c, &pane, "ended");
    let mut saved = || match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => {
            workspace["projects"][0]["tabs"][0]["root"]["pane"]["agent"].clone()
        }
        other => panic!("{other:?}"),
    };
    wait_for("the conversation forgotten", 6, || saved().is_null());
}

#[test]
fn a_client_cannot_set_a_panes_agent() {
    // Only hook reports (and wake) record what a pane resumes: a client that
    // set it could have a reboot type another conversation, or another
    // folder's, into the pane.
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let (pane, _) = pane(&mut c);
    let set = json!({"type": "set_agent", "pane": pane,
                     "agent": {"harness": "claude", "session": "other", "cwd": "/"}});
    match c.request(Msg::Edit { edit: set }).unwrap() {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::Refused),
        other => panic!("a client set the agent: {other:?}"),
    }
    let ws = match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => serde_json::to_value(workspace).unwrap(),
        other => panic!("{other:?}"),
    };
    assert!(!ws.to_string().contains("\"other\""), "{ws}");
}

/// zettyd's own rule on top of the board (it has no replay): a status no
/// report has confirmed for longer than the board's replay age is idle as
/// soon as the probe sees the shell, before the second miss would end it.
#[test]
fn a_stale_waiting_status_ages_to_idle_on_the_first_miss() {
    use zetty_model::Id;
    use zetty_model::agents::{AgentBoard, AgentReport, AgentState, Harness, ReportSource};
    use zettyd::agents::age_stale_on_miss;

    let t0 = 1_000_000.0;
    let ask = |pane| AgentReport {
        pane,
        harness: Harness::Claude,
        state: AgentState::NeedsAttention,
        at: t0,
        source: ReportSource::Hook,
        confirmed_at: None,
        session: None,
        cwd: None,
        loop_id: None,
        config: None,
        message: None,
    };
    let (mut b, p) = (AgentBoard::default(), Id::random());
    b.apply(ask(p), false, t0);
    assert!(
        !age_stale_on_miss(&mut b, p, t0 + 60.0),
        "a fresh prompt stays"
    );
    let later = t0 + 16.0 * 60.0;
    b.observe_foreground(p, Some(""), later);
    assert!(age_stale_on_miss(&mut b, p, later));
    assert_eq!(b.status(p).map(|a| a.state), Some(AgentState::Idle));
}

// D6: the turn's end and a question are pushed, for the app's banner and
// notification.
#[test]
fn a_finished_turn_is_pushed() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let (pane, _) = pane(&mut c);
    let mut sub = subscriber(&s);
    send_report(&mut c, &pane, "running");
    send_report(&mut c, &pane, "idle");
    let seen = drain(&mut sub, 1.0);
    assert!(
        seen.iter().any(
            |m| matches!(m, Msg::AgentAttention { pane: p, finished: true, .. } if *p == pane)
        ),
        "{seen:?}"
    );
    send_report(&mut c, &pane, "running");
    send_report(&mut c, &pane, "needs_attention");
    let seen = drain(&mut sub, 1.0);
    assert!(
        seen.iter()
            .any(|m| matches!(m, Msg::AgentAttention { pane: p, raised: true, .. } if *p == pane)),
        "{seen:?}"
    );
}
