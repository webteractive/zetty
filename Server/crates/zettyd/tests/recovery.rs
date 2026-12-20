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
    // The torn main file from the first fallback, then both of these.
    assert_eq!(aside, 3);
}

#[test]
fn the_backup_a_server_fell_back_to_survives_its_next_save() {
    // Started from the backup, the next save must not link the torn main
    // file in as the new backup: a second bad write would then leave
    // nothing to fall back to.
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
    let s = Server::start(dir.path());
    let mut c = s.conn();
    edit(
        &mut c,
        json!({"type": "rename_project", "project": project, "name": "third"}),
    );
    let bak = std::fs::read(state.join("workspace.json.bak")).unwrap();
    let bak: serde_json::Value = serde_json::from_slice(&bak)
        .unwrap_or_else(|e| panic!("the backup is {:?}: {e}", String::from_utf8_lossy(&bak)));
    assert_eq!(bak["projects"][0]["name"], json!("first"));
    // The torn file is kept aside, not lost.
    let aside = std::fs::read_dir(&state)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
        .count();
    assert_eq!(aside, 1);
}

#[test]
fn a_workspace_that_parses_but_does_not_hold_together_falls_back() {
    // A pane whose session is not its own (edited by hand, or a bug): the
    // server must not start, probe or end whatever that name reaches.
    let dir = server_dir();
    let mut s = Server::start(dir.path());
    let mut c = s.conn();
    edit(
        &mut c,
        json!({"type": "new_project", "name": "kept", "root": "/tmp", "preserve": true}),
    );
    let a = edit(
        &mut c,
        json!({"type": "new_project", "name": "bad", "root": "/tmp", "preserve": true}),
    );
    let project = a["project"].as_str().unwrap().to_owned();
    edit(
        &mut c,
        json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
    );
    drop(c);
    s.kill();
    let state = dir.path().join("state");
    let main = state.join("workspace.json");
    let mut ws: Value = serde_json::from_slice(&std::fs::read(&main).unwrap()).unwrap();
    ws["projects"][1]["tabs"][0]["root"]["pane"]["session"] = json!("someone-elses");
    std::fs::write(&main, ws.to_string()).unwrap();
    let s = Server::start(dir.path());
    // The backup: the generation before the tab was added.
    let now = workspace(&mut s.conn());
    assert!(!now.to_string().contains("someone-elses"), "{now}");
    assert_eq!(now["projects"][1]["name"], json!("bad"));
    assert_eq!(now["projects"][1]["tabs"], json!([]));
}

#[test]
fn a_pane_without_a_snapshot_is_rebuilt_as_a_plain_shell() {
    let dir = server_dir();
    let mut s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-a")]);
    let mut c = s.conn();
    let (_, name) = project_with_tab(&mut c);
    kill_everything(&mut c);
    drop(c);
    s.kill();
    assert!(!snapshot(dir.path(), &name).exists());
    let s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-b")]);
    let mut c = s.conn();
    assert!(session(&mut c, &name).is_some(), "the pane was not rebuilt");
    assert!(!capture(&mut c, &name).contains("restored"));
}

#[test]
fn stale_checkpoint_temps_are_swept() {
    let dir = server_dir();
    let snaps = common::private_dirs(dir.path(), "state/snapshots");
    let stale = snaps.join(".p-aaaaaaaaaaaa.vt.99999.tmp");
    std::fs::write(&stale, b"half").unwrap();
    let _s = Server::start_env(dir.path(), &[FAST]);
    wait_for("the stale temp file to go", 5, || !stale.exists());
}

#[test]
fn a_snapshot_survives_a_second_reboot_before_the_next_checkpoint() {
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
    // Rebuilt, then rebooted again before any checkpoint ran.
    let mut s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-b")]);
    let mut c = s.conn();
    assert!(session(&mut c, &name).is_some());
    kill_everything(&mut c);
    drop(c);
    s.kill();
    let s = Server::start_env(dir.path(), &[("ZETTY_BOOT_ID", "boot-c")]);
    let mut c = s.conn();
    wait_for("the screen to come back twice", 5, || {
        capture(&mut c, &name).contains("before-reboot")
    });
}

#[test]
fn a_server_that_cannot_save_the_boot_id_still_starts() {
    let dir = server_dir();
    common::private_dirs(dir.path(), "state/boot-id/in-the-way");
    let s = Server::start(dir.path());
    assert!(matches!(
        s.conn().request(Msg::List).unwrap(),
        Msg::Sessions { .. }
    ));
}

/// Starts zettyd expecting it to refuse; returns whether it exited.
fn refuses_to_start(dir: &Path) -> bool {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_zettyd"))
        .args(["serve", "--holder"])
        .arg(common::holder_exe())
        .env("ZETTY_SERVER_DIR", dir)
        .env_remove("ZETTY_STATE_DIR")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return !status.success();
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn nothing_moved_aside(state: &Path) -> bool {
    !std::fs::read_dir(state)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
}

#[test]
fn a_workspace_that_cannot_be_read_is_left_alone() {
    use std::os::unix::fs::PermissionsExt;
    let dir = server_dir();
    let mut s = Server::start(dir.path());
    project_with_tab(&mut s.conn());
    kill_everything(&mut s.conn());
    s.kill();
    let state = dir.path().join("state");
    let file = state.join("workspace.json");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let refused = refuses_to_start(dir.path());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(refused, "started without the workspace it could not read");
    assert!(file.exists() && nothing_moved_aside(&state));
}

#[test]
fn a_newer_workspace_is_refused_even_when_it_does_not_parse() {
    let dir = server_dir();
    let state = common::private_dirs(dir.path(), "state");
    let file = state.join("workspace.json");
    std::fs::write(
        &file,
        br#"{"version": 9, "seq": 4, "projects": [{"kind": "from-the-future"}]}"#,
    )
    .unwrap();
    assert!(refuses_to_start(dir.path()));
    assert!(file.exists() && nothing_moved_aside(&state));
}

#[test]
fn snapshots_outlive_a_workspace_that_could_not_be_read() {
    let dir = server_dir();
    common::private_dirs(dir.path(), "state/snapshots");
    let state = dir.path().join("state");
    std::fs::write(state.join("workspace.json"), b"{ torn").unwrap();
    std::fs::write(state.join("workspace.json.bak"), b"{ torn too").unwrap();
    let snap = state.join("snapshots/p-aaaaaaaaaaaa.vt");
    std::fs::write(&snap, b"a screen").unwrap();
    let _s = Server::start_env(dir.path(), &[FAST]);
    std::thread::sleep(Duration::from_millis(2500));
    assert!(
        snap.exists(),
        "the screens of a workspace set aside were deleted"
    );
}

/// Runs a pane whose agent reported `config`, reboots, and returns what the
/// rebuilt pane shows after up to `secs`, or once it shows `expect`.
fn reboot_with_agent(
    config: Option<&str>,
    extra: &[(&str, &str)],
    expect: &str,
    secs: u64,
) -> String {
    reboot_with(config, extra, None, false, expect, secs)
}

/// `reboot_with_agent`, with `rc` run by each pane's shell as it starts, and
/// the agent's own end reported just before the machine goes down when
/// `ended` (a shutdown's SIGTERM runs Claude's SessionEnd hook).
fn reboot_with(
    config: Option<&str>,
    extra: &[(&str, &str)],
    rc: Option<&str>,
    ended: bool,
    expect: &str,
    secs: u64,
) -> String {
    let dir = server_dir();
    let shell = common::fake_harness_rc(dir.path(), false, rc);
    let mut env = vec![("SHELL", shell.as_str()), ("ZETTY_BOOT_ID", "boot-a")];
    env.extend_from_slice(extra);
    let mut s = Server::start_env(dir.path(), &env);
    let mut c = s.conn();
    let (_, name) = project_with_tab(&mut c);
    if let Some(config) = config {
        let ws = workspace(&mut c);
        let pane = ws["projects"][0]["tabs"][0]["root"]["pane"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let report = json!({"pane": pane, "harness": "claude", "state": "running", "at": 1.0,
                            "session": "conv-9", "cwd": "/tmp", "config": config});
        assert!(matches!(
            c.request(Msg::AgentReport { report }).unwrap(),
            Msg::Reported
        ));
        if ended {
            let report = json!({"pane": pane, "harness": "claude", "state": "ended", "at": 2.0,
                                "session": "conv-9", "cwd": "/tmp", "config": config});
            assert!(matches!(
                c.request(Msg::AgentReport { report }).unwrap(),
                Msg::Reported
            ));
        }
    }
    kill_everything(&mut c);
    drop(c);
    s.kill();
    env[1] = ("ZETTY_BOOT_ID", "boot-b");
    let s = Server::start_env(dir.path(), &env);
    let mut c = s.conn();
    assert!(session(&mut c, &name).is_some(), "the pane was not rebuilt");
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let t = capture(&mut c, &name);
        if t.contains(expect) || Instant::now() > deadline {
            return t;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn an_agent_pane_resumes_its_conversation_after_a_reboot() {
    let t = reboot_with_agent(Some(""), &[], "fake-claude args=--resume conv-9", 10);
    assert!(t.contains("fake-claude args=--resume conv-9"), "{t}");
}

#[test]
fn resume_runs_under_the_panes_account() {
    let t = reboot_with_agent(Some("/tmp/acct-x"), &[], "cfg=/tmp/acct-x.", 10);
    assert!(t.contains("cfg=/tmp/acct-x."), "{t}");
    // The default login, even when the server's own environment names one.
    let t = reboot_with_agent(Some(""), &[("CLAUDE_CONFIG_DIR", "/tmp/wrong")], "cfg=", 10);
    assert!(t.contains("cfg=unset."), "{t}");
}

#[test]
fn a_pane_without_a_conversation_comes_back_as_a_shell() {
    let t = reboot_with_agent(None, &[], "fake-claude", 5);
    assert!(!t.contains("fake-claude"), "{t}");
}

#[test]
fn a_reported_end_during_shutdown_still_resumes() {
    let t = reboot_with(
        Some(""),
        &[],
        None,
        true,
        "fake-claude args=--resume conv-9",
        10,
    );
    assert!(t.contains("fake-claude args=--resume conv-9"), "{t}");
}

#[test]
fn resume_waits_for_a_program_in_front_at_startup() {
    // The shell's startup runs a program in front (an update check, a
    // greeting) right as the replayed screen settles.
    let t = reboot_with(
        Some(""),
        &[],
        Some("set -m\nsleep 2\n"),
        false,
        "fake-claude args=--resume conv-9",
        14,
    );
    assert!(t.contains("fake-claude args=--resume conv-9"), "{t}");
}

#[test]
fn a_startup_prompt_does_not_eat_the_resume_line() {
    // The shell's startup is slow (the shell itself busy), then asks a
    // question (an update check) in a program of its own, which reads
    // whatever is typed next. Only after the reboot, so the agent pane's
    // screen is saved first, as an agent's always is.
    let dir = server_dir();
    let flag = dir.path().join("rebooted");
    let answer = dir.path().join("answer");
    let rc = format!(
        "if [ -e '{}' ]; then\nend=$(($(date +%s) + 2))\nwhile [ \"$(date +%s)\" -lt \"$end\" ]; do :; done\nset -m\nprintf 'Update? [Y/n] '\nhead -n 1 > '{}'\nfi\n",
        flag.display(),
        answer.display()
    );
    let shell = common::fake_harness_rc(dir.path(), false, Some(&rc));
    let mut env = vec![("SHELL", shell.as_str()), ("ZETTY_BOOT_ID", "boot-a"), FAST];
    let mut s = Server::start_env(dir.path(), &env);
    let mut c = s.conn();
    let (_, name) = project_with_tab(&mut c);
    let ws = workspace(&mut c);
    let pane = ws["projects"][0]["tabs"][0]["root"]["pane"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let report = json!({"pane": pane, "harness": "claude", "state": "running", "at": 1.0,
                        "session": "conv-9", "cwd": "/tmp", "config": ""});
    assert!(matches!(
        c.request(Msg::AgentReport { report }).unwrap(),
        Msg::Reported
    ));
    type_into(&s, &name, "echo agent-screen\r");
    let file = snapshot(dir.path(), &name);
    wait_for("the agent's screen saved", 10, || {
        std::fs::read_to_string(&file).is_ok_and(|t| t.contains("agent-screen"))
    });
    std::fs::write(&flag, "").unwrap();
    kill_everything(&mut c);
    drop(c);
    s.kill();
    env[1] = ("ZETTY_BOOT_ID", "boot-b");
    let s = Server::start_env(dir.path(), &env);
    let mut c = s.conn();
    std::thread::sleep(Duration::from_secs(6));
    let read = std::fs::read_to_string(&answer).unwrap_or_default();
    let shown = capture(&mut c, &name);
    assert!(
        !read.contains("resume"),
        "the startup prompt read the resume line: {read:?}"
    );
    assert!(!shown.contains("fake-claude"), "{shown}");
}
