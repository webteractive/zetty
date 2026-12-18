mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use common::{Server, alive, server_dir};
use serde_json::{Value, json};
use zetty_proto::{Frame, Msg};
use zettyd::client::Conn;

const FAST: (&str, &str) = ("ZETTY_CHECKPOINT_SECS", "1");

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

/// A project with one tab: (project id, the pane's session name).
fn project_with_tab(conn: &mut Conn) -> (String, String) {
    let a = edit(
        conn,
        json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        conn,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    (
        project,
        a["created"][0]["session"].as_str().unwrap().to_owned(),
    )
}

fn session(conn: &mut Conn, name: &str) -> Option<zetty_proto::SessionInfo> {
    match conn.request(Msg::List).unwrap() {
        Msg::Sessions { sessions } => sessions.into_iter().find(|s| s.name == name),
        other => panic!("{other:?}"),
    }
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn type_into(server: &Server, name: &str, text: &str) {
    let socket = match server
        .conn()
        .request(Msg::Resolve { name: name.into() })
        .unwrap()
    {
        Msg::Resolved { socket } => socket,
        other => panic!("{other:?}"),
    };
    let mut h = Conn::connect(Path::new(&socket), "test").unwrap();
    h.send(&Frame::Input(text.as_bytes().to_vec())).unwrap();
}

fn capture(conn: &mut Conn, name: &str) -> String {
    let to = Msg::To {
        name: name.into(),
        msg: Box::new(Msg::Capture { vt: false }),
    };
    match conn.request(to).unwrap() {
        Msg::Captured { text } => text,
        other => panic!("{other:?}"),
    }
}

fn snapshot(dir: &Path, name: &str) -> PathBuf {
    dir.join("state/snapshots").join(format!("{name}.vt"))
}

fn modified(p: &Path) -> SystemTime {
    std::fs::metadata(p).unwrap().modified().unwrap()
}

/// What a reboot does to sessions: every holder and its program gone.
fn kill_everything(conn: &mut Conn) {
    if let Msg::Sessions { sessions } = conn.request(Msg::List).unwrap() {
        for s in sessions {
            unsafe {
                libc::kill(-s.child_pid, libc::SIGKILL);
                libc::kill(s.holder_pid, libc::SIGKILL);
            }
            wait_for("the holder to die", 5, || !alive(s.holder_pid));
        }
    }
}

#[test]
fn a_checkpoint_writes_each_screen_once_until_it_changes() {
    let dir = server_dir();
    let s = Server::start_env(dir.path(), &[FAST]);
    let mut c = s.conn();
    let (_, name) = project_with_tab(&mut c);
    type_into(&s, &name, "echo first-mark\r");
    let file = snapshot(dir.path(), &name);
    wait_for("a snapshot with the mark", 10, || {
        std::fs::read_to_string(&file).is_ok_and(|t| t.contains("first-mark"))
    });
    let written = modified(&file);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(
        modified(&file),
        written,
        "an unchanged screen was written again"
    );
    type_into(&s, &name, "echo second-mark\r");
    wait_for("the snapshot to follow the screen", 10, || {
        std::fs::read_to_string(&file).is_ok_and(|t| t.contains("second-mark"))
    });
}

#[test]
fn killed_holders_are_rebuilt_with_their_screen() {
    let dir = server_dir();
    let mut s = Server::start_env(dir.path(), &[FAST, ("ZETTY_BOOT_ID", "boot-a")]);
    let mut c = s.conn();
    let (_, name) = project_with_tab(&mut c);
    type_into(&s, &name, "echo before-reboot\r");
    let file = snapshot(dir.path(), &name);
    wait_for("a snapshot", 10, || {
        std::fs::read_to_string(&file).is_ok_and(|t| t.contains("before-reboot"))
    });
    kill_everything(&mut c);
    drop(c);
    s.kill();

    let s = Server::start_env(dir.path(), &[FAST, ("ZETTY_BOOT_ID", "boot-b")]);
    let mut c = s.conn();
    assert!(session(&mut c, &name).is_some(), "the pane was not rebuilt");
    wait_for("the old screen in the new session", 5, || {
        let t = capture(&mut c, &name);
        t.contains("before-reboot") && t.contains("restored")
    });
}

#[test]
fn alive_holders_are_left_alone_on_restart() {
    let dir = server_dir();
    let mut s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-a")]);
    let mut c = s.conn();
    let (_, name) = project_with_tab(&mut c);
    let pid = session(&mut c, &name).unwrap().holder_pid;
    drop(c);
    s.kill();
    // Even a changed boot id never replaces a holder that is running.
    let s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-b")]);
    assert_eq!(session(&mut s.conn(), &name).unwrap().holder_pid, pid);
}

#[test]
fn a_session_that_ended_without_a_reboot_is_not_restarted() {
    let dir = server_dir();
    let mut s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-a")]);
    let mut c = s.conn();
    let (_, name) = project_with_tab(&mut c);
    kill_everything(&mut c);
    drop(c);
    s.kill();
    let s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-a")]);
    assert!(session(&mut s.conn(), &name).is_none());
}

#[test]
fn hibernated_projects_are_not_rebuilt() {
    let dir = server_dir();
    let mut s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-a")]);
    let mut c = s.conn();
    let (project, name) = project_with_tab(&mut c);
    edit(
        &mut c,
        json!({"type": "set_hibernated", "project": project, "hibernated": true}),
    );
    wait_for("hibernate to end the session", 10, || {
        session(&mut c, &name).is_none()
    });
    drop(c);
    s.kill();
    let s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-b")]);
    assert!(session(&mut s.conn(), &name).is_none());
}

#[test]
fn a_corrupt_workspace_recovers_from_bak() {
    let dir = server_dir();
    let mut s = Server::start(dir.path());
    let mut c = s.conn();
    let a = edit(
        &mut c,
        json!({"type": "new_project", "name": "first", "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    edit(
        &mut c,
        json!({"type": "rename_project", "project": project, "name": "second"}),
    );
    drop(c);
    s.kill();
    let state = dir.path().join("state");
    std::fs::write(state.join("workspace.json"), b"{ torn").unwrap();
    let mut s = Server::start(dir.path());
    assert_eq!(
        workspace(&mut s.conn())["projects"][0]["name"],
        json!("first")
    );
    s.kill();

    // Both unreadable: moved aside, never deleted, and the server starts.
    std::fs::write(state.join("workspace.json"), b"{ torn").unwrap();
    std::fs::write(state.join("workspace.json.bak"), b"{ torn too").unwrap();
    let s = Server::start(dir.path());
    assert_eq!(workspace(&mut s.conn())["projects"], json!([]));
    let aside = std::fs::read_dir(&state)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
        .count();
    assert_eq!(aside, 2);
}
