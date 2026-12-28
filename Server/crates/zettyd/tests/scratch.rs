//! Scratch panes on the server: one the app makes ends once the app is
//! gone; one the CLI makes ends at `ScratchClear` or once it has sat
//! detached at its prompt for `IDLE_DETACHED` (1 s here). Never rebuilt
//! after a reboot.

mod common;

use std::time::{Duration, Instant};

use common::{Server, alive, server_dir};
use zetty_proto::{Frame, Msg};
use zettyd::client::Conn;

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn scratch(c: &mut Conn, owner: Option<&str>) -> (String, String) {
    match c
        .request(Msg::Scratch {
            owner: owner.map(str::to_owned),
        })
        .unwrap()
    {
        Msg::ScratchMade { project, pane } => (project, pane),
        other => panic!("{other:?}"),
    }
}

fn workspace(c: &mut Conn) -> zetty_model::Workspace {
    match c.request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => serde_json::from_value(workspace).unwrap(),
        other => panic!("{other:?}"),
    }
}

fn has_project(c: &mut Conn, id: &str) -> bool {
    workspace(c).projects.iter().any(|p| p.id.to_string() == id)
}

fn session_of(c: &mut Conn, pane: &str) -> String {
    workspace(c)
        .panes()
        .find(|(_, _, p)| p.id.to_string() == pane)
        .unwrap()
        .2
        .session
        .clone()
}

fn type_into(s: &Server, c: &mut Conn, pane: &str, text: &str) {
    let name = session_of(c, pane);
    let socket = match s.conn().request(Msg::Resolve { name }).unwrap() {
        Msg::Resolved { socket } => socket,
        other => panic!("{other:?}"),
    };
    let mut h = Conn::connect(std::path::Path::new(&socket), "test").unwrap();
    h.send(&Frame::Input(text.as_bytes().to_vec())).unwrap();
}

/// Waits until `pane`'s holder says something other than the shell is in
/// front.
fn wait_busy(c: &mut Conn, pane: &str) {
    let name = session_of(c, pane);
    wait_for("the command to be in front", 10, || {
        matches!(
            c.request(Msg::To { name: name.clone(), msg: Box::new(Msg::Info) }).unwrap(),
            Msg::InfoReply(info) if info.foreground.is_some()
        )
    });
}

#[test]
fn a_cli_scratch_pane_needs_no_app() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let (project, pane) = scratch(&mut c, None);
    let ws = workspace(&mut c);
    let p = ws
        .projects
        .iter()
        .find(|p| p.id.to_string() == project)
        .unwrap();
    assert!(p.scratch);
    assert_eq!(p.name, "scratch");
    let (second, _) = scratch(&mut c, None);
    let ws = workspace(&mut c);
    let names: Vec<&str> = ws
        .projects
        .iter()
        .filter(|p| p.scratch)
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, ["scratch", "scratch 2"]);
    assert_ne!(project, second);
    assert!(!session_of(&mut c, &pane).is_empty());
}

#[test]
fn an_app_scratch_pane_ends_after_its_client_is_gone() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[("ZETTY_OWNER_GRACE_SECS", "1")]);
    let mut app = s.conn();
    assert!(matches!(
        app.request(Msg::Claim {
            token: "app-1".into()
        })
        .unwrap(),
        Msg::Claimed
    ));
    let (project, _) = scratch(&mut app, Some("app-1"));
    let mut c = s.conn();
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        has_project(&mut c, &project),
        "ended while the app was there"
    );
    drop(app);
    wait_for("the scratch project to go", 10, || {
        !has_project(&mut c, &project)
    });
}

#[test]
fn a_detached_idle_scratch_pane_is_reaped() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[("ZETTY_SCRATCH_IDLE_SECS", "1")]);
    let mut c = s.conn();
    let (idle, _) = scratch(&mut c, None);
    let (working, pane) = scratch(&mut c, None);
    type_into(&s, &mut c, &pane, "sleep 60\r");
    wait_busy(&mut c, &pane);
    wait_for("the idle scratch project to go", 10, || {
        !has_project(&mut c, &idle)
    });
    std::thread::sleep(Duration::from_secs(2));
    assert!(has_project(&mut c, &working), "a pane at work was reaped");
}

#[test]
fn a_busy_scratch_pane_is_not_cleared_without_force() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    let (project, pane) = scratch(&mut c, None);
    type_into(&s, &mut c, &pane, "sleep 60\r");
    wait_busy(&mut c, &pane);
    match c.request(Msg::ScratchClear { force: false }).unwrap() {
        Msg::Error { message, .. } => assert!(message.contains("busy"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert!(has_project(&mut c, &project));
    assert!(matches!(
        c.request(Msg::ScratchClear { force: true }).unwrap(),
        Msg::Edited { .. }
    ));
    assert!(!has_project(&mut c, &project));
}

#[test]
fn scratch_is_not_rebuilt_after_a_reboot() {
    let dir = server_dir();
    let mut s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-a")]);
    let mut c = s.conn();
    let (project, pane) = scratch(&mut c, None);
    let name = session_of(&mut c, &pane);
    // A reboot: every holder and its program gone.
    if let Msg::Sessions { sessions } = c.request(Msg::List).unwrap() {
        for s in sessions {
            unsafe {
                libc::kill(-s.child_pid, libc::SIGKILL);
                libc::kill(s.holder_pid, libc::SIGKILL);
            }
            wait_for("the holder to die", 5, || !alive(s.holder_pid));
        }
    }
    s.kill();
    let _old = s;
    let s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-b")]);
    let mut c = s.conn();
    assert!(
        !has_project(&mut c, &project),
        "the scratch project came back"
    );
    match c.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => assert!(
            sessions.iter().all(|x| x.name != name),
            "its session was rebuilt"
        ),
        other => panic!("{other:?}"),
    }
}
