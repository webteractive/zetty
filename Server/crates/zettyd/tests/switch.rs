//! Panes taken from the app that still live in zmx or the app: the server
//! keeps them in its tree and leaves them alone until they move here.

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{Server, server_dir};
use serde_json::{Value, json};
use zetty_model::app_format::{AppProject, import};
use zetty_model::{Elsewhere, Id, Project};
use zetty_proto::{ErrorCode, Msg};
use zettyd::client::Conn;

const FIXTURE: &str =
    include_str!("../../../../Tests/ZettyCoreTests/Fixtures/app-format/project.json");
const A: &str = "aaaaaaaabbbb4ccc8dddeeeeeeeeeeee";
const B: &str = "bbbbbbbbcccc4ddd8eeeffffffffffff";
const D: &str = "ddddddddeeee4fff8000111111111111";

fn id(s: &str) -> Id {
    Id::parse(s).unwrap()
}

/// The fixture as the server's, with A in a zmx whose binary records any
/// run of it, and D in the app.
fn project(dir: &Path) -> Project {
    let zmx = dir.join("fake-zmx");
    std::fs::write(
        &zmx,
        format!(
            "#!/bin/sh\necho \"$@\" >> {}\n",
            dir.join("zmx-ran").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&zmx, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let marks = BTreeMap::from([
        (
            id(A),
            Elsewhere::Zmx {
                session: "zetty-aaaaaaaa".into(),
                binary: zmx.display().to_string(),
            },
        ),
        (id(D), Elsewhere::App),
    ]);
    let app: AppProject = serde_json::from_str(FIXTURE).unwrap();
    import(&app, &marks, None).unwrap()
}

fn try_edit(conn: &mut Conn, e: Value) -> Msg {
    conn.request(Msg::Edit { edit: e }).unwrap()
}

fn edit(conn: &mut Conn, e: Value) -> Value {
    match try_edit(conn, e.clone()) {
        Msg::Edited { applied, .. } => applied,
        other => panic!("{e} not applied: {other:?}"),
    }
}

fn import_edit(p: &Project) -> Value {
    json!({"type": "import_project", "project": p})
}

fn pane(conn: &mut Conn, pane: &str) -> Value {
    let ws = match conn.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => workspace,
        other => panic!("{other:?}"),
    };
    let mut found = None;
    fn walk(n: &Value, pane: &str, found: &mut Option<Value>) {
        if let Some(p) = n.get("pane") {
            if p["id"] == pane {
                *found = Some(p.clone());
            }
        } else if let Some(s) = n.get("split") {
            walk(&s["first"], pane, found);
            walk(&s["second"], pane, found);
        }
    }
    for p in ws["projects"].as_array().unwrap() {
        for t in p["tabs"].as_array().unwrap() {
            walk(&t["root"], pane, &mut found);
        }
    }
    found.unwrap_or_else(|| panic!("no pane {pane} in {ws}"))
}

fn session_of(pane: &str) -> String {
    format!("p-{}", &pane[..12])
}

fn running(conn: &mut Conn, name: &str) -> bool {
    match conn.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => sessions.iter().any(|s| s.name == name),
        other => panic!("{other:?}"),
    }
}

fn created(applied: &Value) -> Vec<String> {
    applied["created"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn an_imported_zmx_pane_gets_no_server_session() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let p = project(dir.path());
    let applied = edit(&mut c, import_edit(&p));
    assert_eq!(applied["project"], p.id.to_string());
    let made = created(&applied);
    assert_eq!(made.len(), 2, "B and C only: {made:?}");
    assert!(!made.contains(&A.to_owned()) && !made.contains(&D.to_owned()));
    assert!(running(&mut c, &session_of(B)));
    assert!(!running(&mut c, &session_of(A)));
    assert!(!running(&mut c, &session_of(D)));
    assert_eq!(pane(&mut c, A)["elsewhere"]["kind"], "zmx");
    assert_eq!(pane(&mut c, D)["elsewhere"]["kind"], "app");
    assert!(!dir.path().join("zmx-ran").exists(), "zmx is never run");
}

#[test]
fn move_to_server_starts_it_here() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    edit(&mut c, import_edit(&project(dir.path())));
    let applied = edit(&mut c, json!({"type": "move_to_server", "pane": A}));
    assert_eq!(created(&applied), vec![A.to_owned()]);
    assert!(running(&mut c, &session_of(A)));
    assert!(pane(&mut c, A).get("elsewhere").is_none());
    match try_edit(&mut c, json!({"type": "move_to_server", "pane": A})) {
        Msg::Error { message, .. } => assert!(message.contains("already"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert!(!dir.path().join("zmx-ran").exists());
}

#[test]
fn hibernate_clears_elsewhere_and_wake_starts_it_here() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let p = project(dir.path());
    edit(&mut c, import_edit(&p));
    let project = p.id.to_string();
    edit(
        &mut c,
        json!({"type": "set_hibernated", "project": project, "hibernated": true}),
    );
    assert!(pane(&mut c, A).get("elsewhere").is_none());
    assert!(pane(&mut c, D).get("elsewhere").is_none());
    assert!(!dir.path().join("zmx-ran").exists(), "the app ends its zmx");
    let applied = edit(
        &mut c,
        json!({"type": "set_hibernated", "project": project, "hibernated": false}),
    );
    assert_eq!(created(&applied).len(), 4);
    for p in [A, B, D] {
        assert!(running(&mut c, &session_of(p)), "{p}");
    }
}

#[test]
fn a_restart_leaves_elsewhere_alone_but_a_reboot_brings_it_here() {
    let dir = server_dir();
    let mut s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-a")]);
    edit(&mut s.conn(), import_edit(&project(dir.path())));
    s.kill();
    drop(s);

    let mut s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-a")]);
    let mut c = s.conn();
    assert_eq!(pane(&mut c, A)["elsewhere"]["kind"], "zmx");
    assert!(!running(&mut c, &session_of(A)));
    s.kill();
    drop((s, c));

    let s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-b")]);
    let mut c = s.conn();
    for p in [A, D] {
        assert!(pane(&mut c, p).get("elsewhere").is_none(), "{p}");
        assert!(running(&mut c, &session_of(p)), "{p}");
    }
    assert!(!dir.path().join("zmx-ran").exists());
}

#[test]
fn release_keeps_the_sessions_running() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let p = project(dir.path());
    edit(&mut c, import_edit(&p));
    let applied = edit(
        &mut c,
        json!({"type": "release_project", "project": p.id.to_string()}),
    );
    assert_eq!(applied["project"], p.id.to_string());
    assert_eq!(applied["released"]["id"], p.id.to_string());
    assert_eq!(applied["released"]["tabs"].as_array().unwrap().len(), 2);
    assert!(applied["removed"].as_array().unwrap().is_empty());
    match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => {
            assert!(workspace["projects"].as_array().unwrap().is_empty())
        }
        other => panic!("{other:?}"),
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(running(&mut c, &session_of(B)), "its sessions go on");
}

#[test]
fn importing_an_id_twice_is_refused() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let p = project(dir.path());
    edit(&mut c, import_edit(&p));
    match try_edit(&mut c, import_edit(&p)) {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::Exists),
        other => panic!("{other:?}"),
    }
    // Another project id holding the same panes is the same panes twice.
    let mut again = p.clone();
    again.id = Id::random();
    for t in &mut again.tabs {
        t.id = Id::random();
    }
    match try_edit(&mut c, import_edit(&again)) {
        Msg::Error { code, message } => {
            assert_eq!(code, ErrorCode::Exists);
            assert!(message.contains(A), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn busy_and_restart_agent_name_where_it_lives() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    edit(&mut c, import_edit(&project(dir.path())));
    let mut ask = || match c
        .request(Msg::Busy {
            panes: vec![A.into(), B.into(), D.into()],
            hibernating: false,
        })
        .unwrap()
    {
        Msg::BusyPanes { busy } => busy,
        other => panic!("{other:?}"),
    };
    // B's login shell may still run its profile's programs at first.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut busy = ask();
    while busy.len() > 2 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
        busy = ask();
    }
    assert_eq!(
        busy,
        vec![
            json!({"pane": &A[..8], "command": "in zmx"}),
            json!({"pane": &D[..8], "command": "in the app"}),
        ],
        "B runs only its shell"
    );
    match c
        .request(Msg::RestartAgent {
            pane: A.into(),
            force: true,
            keep_input: false,
        })
        .unwrap()
    {
        Msg::Error { message, .. } => assert!(message.contains("zmx"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_released_project_imported_again_keeps_its_sessions() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let p = project(dir.path());
    edit(&mut c, import_edit(&p));
    let pid = |c: &mut Conn| match c.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => sessions
            .into_iter()
            .find(|s| s.name == session_of(B))
            .map(|s| s.holder_pid),
        other => panic!("{other:?}"),
    };
    let before = pid(&mut c).unwrap();
    edit(
        &mut c,
        json!({"type": "release_project", "project": p.id.to_string()}),
    );
    // Switched back and then over again: the server's panes are adopted.
    edit(&mut c, import_edit(&p));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(pid(&mut c), Some(before));
}

#[test]
fn closing_an_elsewhere_pane_touches_no_holder_named_after_it() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let mut p = project(dir.path());
    // A holder already runs under the name A would have here.
    let name = session_of(A);
    match c
        .request(Msg::Create(zetty_proto::CreateSession {
            name: Some(name.clone()),
            cwd: "/".into(),
            command: Vec::new(),
            env: Vec::new(),
            cols: 80,
            rows: 24,
        }))
        .unwrap()
    {
        Msg::Created(_) => {}
        other => panic!("{other:?}"),
    }
    p.name = "other".into();
    edit(&mut c, import_edit(&p));
    edit(&mut c, json!({"type": "close_pane", "pane": A}));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(running(&mut c, &name), "it was never this pane's");
}

/// The fixture through the app's own message, A in zmx and D in the app.
fn import_app(c: &mut Conn, dir: &Path) -> Value {
    let zmx = dir.join("fake-zmx");
    std::fs::write(&zmx, "#!/bin/sh\n").unwrap();
    let app: Value = serde_json::from_str(FIXTURE).unwrap();
    let elsewhere = json!({
        "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE": {"kind": "zmx", "session": "zetty-aaaaaaaa", "binary": zmx.display().to_string()},
        "DDDDDDDD-EEEE-4FFF-8000-111111111111": {"kind": "app"},
    });
    match c
        .request(Msg::ImportProject {
            project: app.clone(),
            elsewhere,
            client: None,
        })
        .unwrap()
    {
        Msg::Edited { .. } => app,
        other => panic!("{other:?}"),
    }
}

/// The fixture with its first tab cut down to A alone (B and C gone) and a
/// new tab holding E.
fn replaced_layout(app: &Value) -> Value {
    let mut app = app.clone();
    let tabs = app["sessions"][0]["tabs"].as_array_mut().unwrap();
    let a = tabs[0]["layout"]["root"]["split"]["first"].clone();
    tabs[0]["layout"]["root"] = a;
    let mut e = tabs[1].clone();
    e["id"] = json!("33333333-4444-4555-8666-777777777777");
    e["layout"]["root"]["leaf"]["_0"]["id"] = json!("EEEEEEEE-1111-4222-8333-344444444444");
    tabs.push(e);
    app
}

#[test]
fn replace_project_neither_starts_nor_ends_sessions() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let app = import_app(&mut c, dir.path());
    assert!(running(&mut c, &session_of(B)));
    let next = replaced_layout(&app);
    let e_id = next["sessions"][0]["tabs"][2]["layout"]["root"]["leaf"]["_0"]["id"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .replace('-', "");
    match c
        .request(Msg::ReplaceProject {
            project: next,
            elsewhere: json!({"AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE": {"kind": "app"}}),
            client: None,
        })
        .unwrap()
    {
        Msg::Edited { applied, .. } => {
            assert!(created(&applied).is_empty(), "{applied}");
            assert!(
                applied["removed"].as_array().is_none_or(|r| r.is_empty()),
                "{applied}"
            );
        }
        other => panic!("{other:?}"),
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(
        running(&mut c, &session_of(B)),
        "B's holder is the app's to end"
    );
    assert!(
        !running(&mut c, &session_of(&e_id)),
        "E is the app's to start"
    );
    assert_eq!(
        pane(&mut c, A)["elsewhere"]["kind"],
        "app",
        "the new marks are kept"
    );
    let _ = pane(&mut c, &e_id);
}

#[test]
fn replace_of_an_unknown_project_is_not_found() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let app: Value = serde_json::from_str(FIXTURE).unwrap();
    match s
        .conn()
        .request(Msg::ReplaceProject {
            project: app,
            elsewhere: Value::Null,
            client: None,
        })
        .unwrap()
    {
        Msg::Error { code, .. } => assert_eq!(code, ErrorCode::NotFound),
        other => panic!("{other:?}"),
    }
}

/// After a reboot the server rebuilds a switched project's panes; an app
/// that launched before it had rebuilt gives a pane a zmx session and marks
/// it so. The server's holder for that pane must end, or it runs unseen.
#[test]
fn marking_a_running_server_pane_elsewhere_ends_its_holder() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let app = import_app(&mut c, dir.path());
    assert!(running(&mut c, &session_of(B)));
    match c
        .request(Msg::ReplaceProject {
            project: app,
            elsewhere: json!({
                "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE": {"kind": "app"},
                "BBBBBBBB-CCCC-4DDD-8EEE-FFFFFFFFFFFF": {"kind": "app"},
                "DDDDDDDD-EEEE-4FFF-8000-111111111111": {"kind": "app"},
            }),
            client: None,
        })
        .unwrap()
    {
        Msg::Edited { .. } => {}
        other => panic!("{other:?}"),
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while running(&mut c, &session_of(B)) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(!running(&mut c, &session_of(B)), "B's unseen holder ended");
    assert_eq!(pane(&mut c, B)["elsewhere"]["kind"], "app");
}

/// The app sends a switched project after each save that changed it, also
/// when only what the server drops changed (titles, view state): a replace
/// that leaves the server's copy as it was costs no write and no broadcast,
/// so its seq stays.
#[test]
fn a_replace_that_changes_nothing_keeps_the_seq() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let app = import_app(&mut c, dir.path());
    let seq = |c: &mut Conn| match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => workspace["seq"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    let marks = || {
        let zmx = dir.path().join("fake-zmx");
        json!({
            "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE": {"kind": "zmx", "session": "zetty-aaaaaaaa", "binary": zmx.display().to_string()},
            "DDDDDDDD-EEEE-4FFF-8000-111111111111": {"kind": "app"},
        })
    };
    let before = seq(&mut c);
    for _ in 0..2 {
        match c
            .request(Msg::ReplaceProject {
                project: app.clone(),
                elsewhere: marks(),
                client: None,
            })
            .unwrap()
        {
            Msg::Edited { seq, .. } => assert_eq!(seq, before),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(seq(&mut c), before);
    // A real change still counts.
    match c
        .request(Msg::ReplaceProject {
            project: app,
            elsewhere: json!({}),
            client: None,
        })
        .unwrap()
    {
        Msg::Edited { seq, .. } => assert_eq!(seq, before + 1),
        other => panic!("{other:?}"),
    }
}

/// Once the app says zettyd owns hibernation, the app's layout (which still
/// says awake) does not wake a project zettyd put away.
#[test]
fn replace_project_keeps_the_servers_hibernated_flag_once_owned() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let app = import_app(&mut c, dir.path());
    let project = app["id"].as_str().unwrap().to_lowercase().replace('-', "");
    let hibernated = |c: &mut Conn| match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => workspace["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == project.as_str())
            .map(|p| p["hibernated"].as_bool().unwrap_or(false))
            .unwrap(),
        other => panic!("{other:?}"),
    };
    let replace = |c: &mut Conn| match c
        .request(Msg::ReplaceProject {
            project: app.clone(),
            elsewhere: json!({}),
            client: None,
        })
        .unwrap()
    {
        Msg::Edited { .. } => {}
        other => panic!("{other:?}"),
    };
    let put_away = |c: &mut Conn| {
        edit(
            c,
            json!({"type": "set_hibernated", "project": project, "hibernated": true}),
        );
    };

    // Before the cut-over the app's flag still wins.
    put_away(&mut c);
    replace(&mut c);
    assert!(!hibernated(&mut c), "the app's layout says awake");

    match c.request(Msg::OwnHibernation).unwrap() {
        Msg::Edited { .. } => {}
        other => panic!("{other:?}"),
    }
    put_away(&mut c);
    replace(&mut c);
    assert!(hibernated(&mut c), "zettyd's own flag is kept");
}

// The handover outlives a zettyd restart: a ReplaceProject the app sends
// before it says OwnHibernation again cannot wake a project zettyd put
// away (final review, Important 7).
#[test]
fn the_handover_survives_a_restart() {
    let dir = server_dir();
    let mut s = Server::start(dir.path());
    let mut c = s.conn();
    let app = import_app(&mut c, dir.path());
    let project = app["id"].as_str().unwrap().to_lowercase().replace('-', "");
    assert!(matches!(
        c.request(Msg::OwnHibernation).unwrap(),
        Msg::Edited { .. }
    ));
    edit(
        &mut c,
        json!({"type": "set_hibernated", "project": project, "hibernated": true}),
    );
    drop(c);
    s.kill();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    assert!(matches!(
        c.request(Msg::ReplaceProject {
            project: app.clone(),
            elsewhere: json!({}),
            client: None,
        })
        .unwrap(),
        Msg::Edited { .. }
    ));
    let hibernated = match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => workspace["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == project.as_str())
            .map(|p| p["hibernated"].as_bool().unwrap_or(false))
            .unwrap(),
        other => panic!("{other:?}"),
    };
    assert!(
        hibernated,
        "the app's layout woke a project zettyd put away"
    );
}
