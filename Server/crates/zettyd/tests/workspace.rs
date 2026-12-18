mod common;

use std::time::{Duration, Instant};

use common::{Server, alive, server_dir};
use serde_json::{Value, json};
use zetty_proto::{ErrorCode, Frame, Msg};
use zettyd::client::Conn;

fn edit(conn: &mut Conn, e: Value) -> Value {
    match conn.request(Msg::Edit { edit: e.clone() }).unwrap() {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

fn workspace(conn: &mut Conn) -> Value {
    match conn.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => workspace,
        other => panic!("{other:?}"),
    }
}

fn new_project(conn: &mut Conn) -> String {
    let a = edit(
        conn,
        json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
    );
    a["project"].as_str().unwrap().to_owned()
}

/// A new tab's pane: (pane id, session name).
fn new_tab(conn: &mut Conn, project: &str) -> (String, String) {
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

fn holder_pid(conn: &mut Conn, session: &str) -> Option<i32> {
    match conn.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => sessions
            .iter()
            .find(|s| s.name == session)
            .map(|s| s.holder_pid),
        other => panic!("{other:?}"),
    }
}

fn session_count(conn: &mut Conn) -> usize {
    match conn.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => sessions.len(),
        other => panic!("{other:?}"),
    }
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Types into a session through its holder and waits for `expect` on screen.
fn type_and_see(server: &Server, session: &str, text: &str, expect: &str) {
    let mut c = server.conn();
    let socket = match c
        .request(Msg::Resolve {
            name: session.into(),
        })
        .unwrap()
    {
        Msg::Resolved { socket } => socket,
        other => panic!("{other:?}"),
    };
    let mut h = Conn::connect(std::path::Path::new(&socket), "test").unwrap();
    h.send(&Frame::Input(text.as_bytes().to_vec())).unwrap();
    wait_for(expect, || {
        let to = Msg::To {
            name: session.into(),
            msg: Box::new(Msg::Capture { vt: false }),
        };
        matches!(c.request(to).unwrap(), Msg::Captured { text } if text.contains(expect))
    });
}

#[test]
fn new_tab_starts_a_holder_and_lists_it() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let project = new_project(&mut c);
    let (pane, session) = new_tab(&mut c, &project);
    assert!(
        holder_pid(&mut c, &session).is_some(),
        "no holder for {session}"
    );
    let ws = workspace(&mut c);
    assert_eq!(
        ws["projects"][0]["tabs"][0]["root"]["pane"]["id"],
        json!(pane)
    );
    type_and_see(
        &s,
        &session,
        "echo pane=$ZETTY_PANE\r",
        &format!("pane={pane}"),
    );
}

#[test]
fn close_pane_kills_its_holder() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let project = new_project(&mut c);
    let (pane, session) = new_tab(&mut c, &project);
    let pid = holder_pid(&mut c, &session).unwrap();
    let a = edit(&mut c, json!({"type": "close_pane", "pane": pane}));
    assert_eq!(a["removed"][0]["session"], json!(session));
    wait_for("the holder to end", || !alive(pid));
    wait_for("the list to drop it", || {
        holder_pid(&mut c, &session).is_none()
    });
}

#[test]
fn two_subscribers_see_changes_in_the_same_order() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut subs: Vec<Conn> = (0..2).map(|_| s.conn()).collect();
    let mut baseline = Vec::new();
    for sub in &mut subs {
        match sub.request(Msg::Subscribe).unwrap() {
            Msg::WorkspaceChanged { seq, .. } => baseline.push(seq),
            other => panic!("{other:?}"),
        }
    }
    let project = new_project(&mut s.conn());
    let writers: Vec<_> = (0..2)
        .map(|w| {
            let mut c = s.conn();
            let project = project.clone();
            std::thread::spawn(move || {
                for i in 0..5 {
                    edit(&mut c, json!({"type": "rename_project", "project": project, "name": format!("w{w}-{i}")}));
                }
            })
        })
        .collect();
    for w in writers {
        w.join().unwrap();
    }
    let mut seen: Vec<Vec<(u64, String)>> = Vec::new();
    for sub in &mut subs {
        sub.set_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut got = Vec::new();
        while got.len() < 11 {
            match sub.recv().unwrap() {
                Some(Frame::Control(Msg::WorkspaceChanged { seq, workspace })) => {
                    let name = workspace["projects"][0]["name"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned();
                    got.push((seq, name));
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(
            got.windows(2).all(|w| w[0].0 < w[1].0),
            "out of order: {got:?}"
        );
        seen.push(got);
    }
    assert_eq!(seen[0], seen[1], "subscribers disagree");
}

#[test]
fn workspace_survives_a_supervisor_restart_with_the_same_holders() {
    let dir = server_dir();
    let mut s = Server::start(dir.path());
    let mut c = s.conn();
    let project = new_project(&mut c);
    let (pane, session) = new_tab(&mut c, &project);
    let a = edit(
        &mut c,
        json!({"type": "split", "pane": pane, "dir": "vertical", "cwd": "/tmp"}),
    );
    let second = a["created"][0]["session"].as_str().unwrap().to_owned();
    let pids = (
        holder_pid(&mut c, &session).unwrap(),
        holder_pid(&mut c, &second).unwrap(),
    );
    let before = workspace(&mut c);
    drop(c);
    s.kill();

    let s = Server::start(dir.path());
    let mut c = s.conn();
    assert_eq!(workspace(&mut c), before);
    assert_eq!(
        (
            holder_pid(&mut c, &session).unwrap(),
            holder_pid(&mut c, &second).unwrap()
        ),
        pids
    );
    assert_eq!(
        session_count(&mut c),
        2,
        "a restart must not start extra sessions"
    );
}

#[test]
fn hibernate_ends_sessions_and_wake_starts_new_ones() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let project = new_project(&mut c);
    let (_, session) = new_tab(&mut c, &project);
    let pid = holder_pid(&mut c, &session).unwrap();
    edit(
        &mut c,
        json!({"type": "set_hibernated", "project": project, "hibernated": true}),
    );
    wait_for("the holder to end", || !alive(pid));
    wait_for("the list to drop it", || {
        holder_pid(&mut c, &session).is_none()
    });
    edit(
        &mut c,
        json!({"type": "set_hibernated", "project": project, "hibernated": false}),
    );
    let new = holder_pid(&mut c, &session).expect("woken pane has a session");
    assert_ne!(new, pid);
}

#[test]
fn a_custom_server_dir_keeps_its_own_state() {
    // A test or dev zettyd (ZETTY_SERVER_DIR set, ZETTY_STATE_DIR not) must
    // never load or overwrite the real workspace.
    let dir = server_dir();
    let s = Server::start(dir.path());
    new_project(&mut s.conn());
    let saved = std::fs::read(dir.path().join("state/workspace.json")).unwrap();
    let ws: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(ws["projects"][0]["name"], json!("p"));
}

#[test]
fn bad_edits_are_errors() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let nobody = "0".repeat(32);
    match c
        .request(Msg::Edit {
            edit: json!({"type": "close_pane", "pane": nobody}),
        })
        .unwrap()
    {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
        other => panic!("{other:?}"),
    }
    match c
        .request(Msg::Edit {
            edit: json!({"type": "explode"}),
        })
        .unwrap()
    {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::Unsupported),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        workspace(&mut c)["seq"],
        json!(0),
        "failed edits change nothing"
    );
}

fn claim(conn: &mut Conn, token: &str) {
    match conn
        .request(Msg::Claim {
            token: token.into(),
        })
        .unwrap()
    {
        Msg::Claimed => {}
        other => panic!("{other:?}"),
    }
}

/// A tab owned by `token`: (pane id, session name).
fn client_tab(conn: &mut Conn, project: &str, token: &str) -> (String, String) {
    let a = edit(
        conn,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": {"client": token}}),
    );
    let p = &a["created"][0];
    (
        p["id"].as_str().unwrap().to_owned(),
        p["session"].as_str().unwrap().to_owned(),
    )
}

fn has_pane(conn: &mut Conn, pane: &str) -> bool {
    workspace(conn).to_string().contains(pane)
}

#[test]
fn client_owned_panes_end_after_the_grace_period() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[("ZETTY_OWNER_GRACE_SECS", "1")]);
    let mut app = s.conn();
    claim(&mut app, "app-1");
    let project = new_project(&mut app);
    let (pane, session) = client_tab(&mut app, &project, "app-1");
    let pid = holder_pid(&mut app, &session).unwrap();
    drop(app);
    let mut c = s.conn();
    wait_for("the scratch pane to go", || !has_pane(&mut c, &pane));
    wait_for("its session to end", || !alive(pid));
}

#[test]
fn a_reconnect_within_the_grace_keeps_them() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[("ZETTY_OWNER_GRACE_SECS", "2")]);
    let mut app = s.conn();
    claim(&mut app, "app-1");
    let project = new_project(&mut app);
    let (pane, session) = client_tab(&mut app, &project, "app-1");
    drop(app);
    std::thread::sleep(Duration::from_millis(300));
    let mut again = s.conn();
    claim(&mut again, "app-1");
    std::thread::sleep(Duration::from_millis(3000));
    assert!(
        has_pane(&mut again, &pane),
        "a client back in time lost its pane"
    );
    assert!(holder_pid(&mut again, &session).is_some());
}

#[test]
fn server_owned_panes_outlive_every_client() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[("ZETTY_OWNER_GRACE_SECS", "1")]);
    let mut app = s.conn();
    claim(&mut app, "app-1");
    let project = new_project(&mut app);
    let (pane, session) = new_tab(&mut app, &project);
    drop(app);
    std::thread::sleep(Duration::from_millis(2500));
    let mut c = s.conn();
    assert!(has_pane(&mut c, &pane));
    assert!(holder_pid(&mut c, &session).is_some());
}

#[test]
fn unclaimed_panes_found_at_start_end_after_the_grace_period() {
    // A client that never comes back after a supervisor restart.
    let dir = server_dir();
    let mut s = Server::start_env(dir.path(), &[("ZETTY_OWNER_GRACE_SECS", "30")]);
    let mut app = s.conn();
    claim(&mut app, "gone");
    let project = new_project(&mut app);
    let (pane, _) = client_tab(&mut app, &project, "gone");
    drop(app);
    s.kill();
    let s = Server::start_env(dir.path(), &[("ZETTY_OWNER_GRACE_SECS", "1")]);
    let mut c = s.conn();
    wait_for("the unclaimed pane to go", || !has_pane(&mut c, &pane));
}
