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

#[test]
fn a_client_gone_mid_edit_leaves_no_stray_session() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let project = new_project(&mut c);
    for wait in [0u64, 2, 5, 10, 20, 40, 0, 5, 10, 20] {
        let mut gone = s.conn();
        let e = json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"});
        gone.send(&Frame::Control(Msg::Edit { edit: e })).unwrap();
        std::thread::sleep(Duration::from_millis(wait));
        drop(gone);
    }
    std::thread::sleep(Duration::from_secs(1));
    wait_for("every session to belong to a pane", || {
        let panes = workspace(&mut c).to_string().matches("\"session\"").count();
        session_count(&mut c) == panes
    });
}

#[test]
fn requests_sent_before_a_half_close_are_all_answered() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    c.set_timeout(Some(Duration::from_secs(5))).unwrap();
    for _ in 0..20 {
        c.send(&Frame::Control(Msg::List)).unwrap();
    }
    c.stream().shutdown(std::net::Shutdown::Write).unwrap();
    let mut answered = 0;
    while let Ok(Some(_)) = c.recv() {
        answered += 1;
    }
    assert_eq!(answered, 20);
}

#[test]
fn reading_the_workspace_does_not_wait_for_an_edit() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let project = new_project(&mut c);
    let (_, session) = new_tab(&mut c, &project);
    let pid = holder_pid(&mut c, &session).unwrap();
    // A stopped holder makes the wake below wait for it to end, inside the edit.
    unsafe { libc::kill(pid, libc::SIGSTOP) };
    edit(
        &mut c,
        json!({"type": "set_hibernated", "project": project, "hibernated": true}),
    );
    let mut waker = s.conn();
    let p = project.clone();
    let wake = std::thread::spawn(move || {
        waker
            .request(Msg::Edit {
                edit: json!({"type": "set_hibernated", "project": p, "hibernated": false}),
            })
            .unwrap()
    });
    std::thread::sleep(Duration::from_millis(500));
    let t = Instant::now();
    workspace(&mut s.conn());
    let took = t.elapsed();
    unsafe {
        libc::kill(pid, libc::SIGKILL);
        libc::kill(pid, libc::SIGCONT);
    }
    let _ = wake.join();
    assert!(
        took < Duration::from_secs(1),
        "GetWorkspace waited {took:?} for an edit"
    );
}

#[test]
fn a_late_end_leaves_a_new_session_of_the_same_name_alone() {
    use zettyd::registry::Registry;
    use zettyd::sessions::{self, SessionSpec};
    let dir = server_dir();
    let holders = dir.path().join("holders");
    zetty_proto::local::ensure_private_dir(&holders).unwrap();
    let reg = Registry::new(holders);
    let spec = || SessionSpec {
        name: "p-aaaaaaaaaaaa".into(),
        cwd: "/tmp".into(),
        command: vec!["/bin/sh".into(), "-c".into(), "sleep 30".into()],
        env: Vec::new(),
        cols: 0,
        rows: 0,
        replay: None,
    };
    let exe = common::holder_exe();
    let old = sessions::start(&reg, &exe, spec()).unwrap();
    sessions::end(&reg, &old);
    let new = sessions::start(&reg, &exe, spec()).unwrap();
    // The first session's end, arriving late (a hibernate's background end
    // after a wake started the pane again).
    sessions::end(&reg, &old);
    let survived = alive(new.holder_pid) && reg.get("p-aaaaaaaaaaaa").is_some();
    common::kill(new.holder_pid);
    assert!(survived, "a late end of the old session ended the new one");
}

#[test]
fn panes_of_a_client_that_never_claims_end_after_the_grace_period() {
    // Their owner never said Claim, so no connection of it ever closes:
    // without a timer of their own they would stay until a restart.
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[("ZETTY_OWNER_GRACE_SECS", "1")]);
    let mut c = s.conn();
    let project = new_project(&mut c);
    let (pane, _) = client_tab(&mut c, &project, "never-claimed");
    wait_for("the unclaimed pane to go", || !has_pane(&mut c, &pane));
}

fn owned_by(conn: &mut Conn, token: &str) -> usize {
    workspace(conn)
        .to_string()
        .matches(&format!("{{\"client\":\"{token}\"}}"))
        .count()
}

#[test]
fn a_client_back_while_its_panes_are_closing_keeps_the_rest() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[("ZETTY_OWNER_GRACE_SECS", "1")]);
    let mut app = s.conn();
    claim(&mut app, "app-1");
    let project = new_project(&mut app);
    for _ in 0..40 {
        client_tab(&mut app, &project, "app-1");
    }
    assert_eq!(owned_by(&mut app, "app-1"), 40);
    drop(app);
    let mut watch = s.conn();
    let deadline = Instant::now() + Duration::from_secs(10);
    while owned_by(&mut watch, "app-1") == 40 {
        assert!(Instant::now() < deadline, "nothing was closed");
        std::thread::sleep(Duration::from_millis(2));
    }
    // Back while they are closing: once Claimed, what is left stays.
    let mut again = s.conn();
    claim(&mut again, "app-1");
    let kept = owned_by(&mut again, "app-1");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        owned_by(&mut again, "app-1"),
        kept,
        "panes closed after Claimed"
    );
    assert!(
        kept > 0,
        "every pane closed before the claim (the test missed)"
    );
}

// The panes zettyd starts itself carry the project's own environment, and a
// pane's account still wins a clash, as in the app.
#[test]
fn a_pane_zettyd_starts_carries_the_project_environment() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let project = "0123456789abcdef0123456789abcdef";
    let pane = "1123456789abcdef0123456789abcdef";
    let session = "p-1123456789ab";
    edit(
        &mut c,
        json!({"type": "import_project", "project": {
            "id": project, "name": "Env", "root": "/tmp",
            "env": {"ZT_FROM_PROJECT": "yes-it-came"},
            "tabs": [{"id": "2123456789abcdef0123456789abcdef", "title": "t",
                      "root": {"pane": {"id": pane, "cwd": "/tmp", "session": session,
                                        "owner": "server"}}}]}}),
    );
    type_and_see(
        &s,
        session,
        "echo got=$ZT_FROM_PROJECT\r",
        "got=yes-it-came",
    );
    // The values stay in the server: no client's view of the workspace,
    // a tailnet peer's included, or a project taken back carries them.
    let seen = workspace(&mut c).to_string();
    assert!(!seen.contains("yes-it-came"), "{seen}");
    let exported = format!(
        "{:?}",
        c.request(Msg::ExportProject {
            project: project.into(),
            release: false
        })
        .unwrap()
    );
    assert!(exported.contains("Exported"), "{exported}");
    assert!(!exported.contains("yes-it-came"), "{exported}");
    // Nor does a raw release's reply, which carries the project it took out.
    let released = edit(
        &mut c,
        json!({"type": "release_project", "project": project}),
    );
    assert!(released["released"]["id"] == json!(project), "{released}");
    assert!(!released.to_string().contains("yes-it-came"), "{released}");
}
