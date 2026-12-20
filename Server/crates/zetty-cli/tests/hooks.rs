use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zetty_proto::Msg;
use zettyd::client::Conn;

const CLI: &str = env!("CARGO_BIN_EXE_zetty-rs");

fn sibling(name: &str) -> PathBuf {
    Path::new(CLI).with_file_name(name)
}

fn private_dir() -> tempfile::TempDir {
    let d = tempfile::Builder::new()
        .prefix("zh")
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::set_permissions(
        d.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    d
}

struct Server {
    child: Child,
    dir: tempfile::TempDir,
}

impl Server {
    fn start() -> Server {
        let dir = private_dir();
        let child = Command::new(sibling("zettyd"))
            .args(["serve", "--holder"])
            .arg(sibling("zetty-holder"))
            .env("ZETTY_SERVER_DIR", dir.path())
            .env("SHELL", "/bin/sh")
            .env_remove("ZETTY_STATE_DIR")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let s = Server { child, dir };
        let deadline = Instant::now() + Duration::from_secs(5);
        while Conn::connect(&s.socket(), "test").is_err() {
            assert!(Instant::now() < deadline, "zettyd did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        s
    }

    fn socket(&self) -> PathBuf {
        self.dir.path().join("zettyd.sock")
    }

    fn conn(&self) -> Conn {
        Conn::connect(&self.socket(), "test").unwrap()
    }

    /// A pane in a new project: its id.
    fn pane(&self) -> String {
        let mut c = self.conn();
        let edit = |c: &mut Conn, e: Value| match c.request(Msg::Edit { edit: e }).unwrap() {
            Msg::Edited { applied, .. } => applied,
            other => panic!("{other:?}"),
        };
        let a = edit(
            &mut c,
            json!({"type": "new_project", "name": "p", "root": "/tmp", "preserve": true}),
        );
        let project = a["project"].as_str().unwrap().to_owned();
        let a = edit(
            &mut c,
            json!({"type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"}),
        );
        a["created"][0]["id"].as_str().unwrap().to_owned()
    }

    fn agent(&self, pane: &str) -> Value {
        match self.conn().request(Msg::GetAgents).unwrap() {
            Msg::Agents { agents } => agents[pane].clone(),
            other => panic!("{other:?}"),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Ok(entries) = std::fs::read_dir(self.dir.path().join("holders")) {
            for e in entries.flatten() {
                if let Ok(info) = serde_json::from_slice::<zetty_proto::SessionInfo>(
                    &std::fs::read(e.path()).unwrap_or_default(),
                ) {
                    unsafe {
                        libc::kill(-info.child_pid, libc::SIGKILL);
                        libc::kill(info.holder_pid, libc::SIGKILL);
                    }
                }
            }
        }
    }
}

/// Runs `zetty-rs hook claude <state>` as Claude would: the payload on stdin.
fn hook(dir: Option<&Path>, pane: Option<&str>, state: &str, payload: Value) -> Output {
    let mut cmd = Command::new(CLI);
    cmd.args(["hook", "claude", state])
        .env_remove("ZETTY_PANE")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("ZETTY_STATE_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match dir {
        Some(d) => cmd.env("ZETTY_SERVER_DIR", d),
        None => cmd.env("ZETTY_SERVER_DIR", "/nonexistent/zetty-test"),
    };
    if let Some(p) = pane {
        cmd.env("ZETTY_PANE", p);
    }
    let mut child = cmd.spawn().unwrap();
    // A hook with nothing to report exits without reading its payload: the
    // write may then find the pipe closed.
    let _ = child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes());
    child.wait_with_output().unwrap()
}

#[test]
fn hook_reports_to_the_server_for_its_pane() {
    let s = Server::start();
    let pane = s.pane();
    let out = hook(
        Some(s.dir.path()),
        Some(&pane),
        "running",
        json!({"session_id": "s-77", "cwd": "/tmp", "hook_event_name": "UserPromptSubmit"}),
    );
    assert!(out.status.success(), "{out:?}");
    let agent = s.agent(&pane);
    assert_eq!(agent["state"], "running", "{agent}");
    assert_eq!(agent["session"], "s-77");
    assert_eq!(agent["config"], "", "the default login is reported as \"\"");
}

#[test]
fn hook_outside_a_server_pane_is_silent_and_succeeds() {
    let payload = json!({"session_id": "s", "cwd": "/tmp", "hook_event_name": "Stop"});
    for (pane, why) in [
        (None, "no pane"),
        (Some("0123456789abcdef0123456789abcdef"), "no server"),
    ] {
        let out = hook(None, pane, "idle", payload.clone());
        assert!(out.status.success(), "{why}: {out:?}");
        assert!(
            out.stdout.is_empty() && out.stderr.is_empty(),
            "{why}: {out:?}"
        );
    }
    // A pane the server does not know: still silent, still a success.
    let s = Server::start();
    let out = hook(
        Some(s.dir.path()),
        Some("0123456789abcdef0123456789abcdef"),
        "idle",
        payload,
    );
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
}

#[test]
fn hook_drops_non_decision_notifications() {
    let s = Server::start();
    let pane = s.pane();
    let d = Some(s.dir.path());
    hook(
        d,
        Some(&pane),
        "running",
        json!({"session_id": "s", "hook_event_name": "UserPromptSubmit"}),
    );
    hook(
        d,
        Some(&pane),
        "needsAttention",
        json!({"session_id": "s", "hook_event_name": "Notification", "notification_type": "idle_prompt"}),
    );
    assert_eq!(
        s.agent(&pane)["state"],
        "running",
        "an idle notice is not a decision"
    );
    hook(
        d,
        Some(&pane),
        "needsAttention",
        json!({"session_id": "s", "hook_event_name": "Notification", "notification_type": "permission_prompt"}),
    );
    assert_eq!(s.agent(&pane)["state"], "needs_attention");
}

fn hooks(args: &[&str], claude_dir: &Path) -> Output {
    Command::new(CLI)
        .arg("hooks")
        .args(args)
        .arg("--claude-dir")
        .arg(claude_dir)
        .output()
        .unwrap()
}

const OTHER: &str = r#"{
  "model": "opus",
  "hooks": {
    "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "other-tool check"}]}]
  }
}"#;

fn settings(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("settings.json")).unwrap()).unwrap()
}

#[test]
fn install_merges_and_keeps_other_hooks() {
    let d = private_dir();
    std::fs::write(d.path().join("settings.json"), OTHER).unwrap();
    let out = hooks(&["install"], d.path());
    assert!(out.status.success(), "{out:?}");
    let s = settings(d.path());
    assert_eq!(s["model"], "opus");
    for event in [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "PermissionRequest",
        "Notification",
        "Stop",
        "SessionEnd",
    ] {
        let groups = s["hooks"][event]
            .as_array()
            .unwrap_or_else(|| panic!("{event} missing"));
        assert!(
            groups.iter().any(|g| g["hooks"][0]["command"]
                .as_str()
                .unwrap()
                .contains(" hook claude ")),
            "{event}"
        );
    }
    let pre = s["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[0]["hooks"][0]["command"], "other-tool check");
    let note = &s["hooks"]["Notification"][0];
    assert_eq!(note["matcher"], "permission_prompt|elicitation_dialog");
    assert!(
        note["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .ends_with(" hook claude needsAttention")
    );
    let status = hooks(&["status"], d.path());
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("installed"),
        "{status:?}"
    );
}

#[test]
fn install_twice_changes_nothing() {
    let d = private_dir();
    std::fs::write(d.path().join("settings.json"), OTHER).unwrap();
    hooks(&["install"], d.path());
    let first = std::fs::read(d.path().join("settings.json")).unwrap();
    hooks(&["install"], d.path());
    assert_eq!(
        std::fs::read(d.path().join("settings.json")).unwrap(),
        first
    );
}

#[test]
fn uninstall_removes_only_ours() {
    let d = private_dir();
    std::fs::write(d.path().join("settings.json"), OTHER).unwrap();
    hooks(&["install"], d.path());
    let out = hooks(&["uninstall"], d.path());
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        settings(d.path()),
        serde_json::from_str::<Value>(OTHER).unwrap()
    );
    let status = hooks(&["status"], d.path());
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("not installed"),
        "{status:?}"
    );
}

#[test]
fn install_from_a_build_folder_warns_that_cargo_clean_breaks_the_hooks() {
    // The tests run target/debug/zetty-rs, which is what a developer's
    // install would point every Claude hook at.
    let d = private_dir();
    let out = hooks(&["install"], d.path());
    assert!(out.status.success(), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("warning") && err.contains("cargo clean"),
        "{err}"
    );
    // Not on a status or an uninstall.
    let out = hooks(&["status"], d.path());
    assert!(out.stderr.is_empty(), "{out:?}");
}

#[test]
fn install_keeps_a_command_added_to_our_group() {
    let d = private_dir();
    std::fs::write(d.path().join("settings.json"), OTHER).unwrap();
    hooks(&["install"], d.path());
    let mut s = settings(d.path());
    let stop = s["hooks"]["Stop"][0]["hooks"].as_array_mut().unwrap();
    stop.push(json!({"type": "command", "command": "my-extra"}));
    std::fs::write(
        d.path().join("settings.json"),
        serde_json::to_vec_pretty(&s).unwrap(),
    )
    .unwrap();
    let out = hooks(&["install"], d.path());
    assert!(out.status.success(), "{out:?}");
    let stop = settings(d.path())["hooks"]["Stop"].clone();
    let commands: Vec<&str> = stop
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["hooks"].as_array().unwrap())
        .map(|h| h["command"].as_str().unwrap())
        .collect();
    assert_eq!(commands.len(), 2, "{commands:?}");
    assert!(commands.contains(&"my-extra"), "{commands:?}");
    assert!(
        commands.iter().any(|c| c.ends_with(" hook claude idle")),
        "{commands:?}"
    );
}

#[test]
fn install_refuses_an_event_that_is_not_a_list() {
    let d = private_dir();
    let file = d.path().join("settings.json");
    let odd = r#"{"hooks": {"Stop": "not a list"}}"#;
    std::fs::write(&file, odd).unwrap();
    let out = hooks(&["install"], d.path());
    assert!(!out.status.success(), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("Stop"), "{err}");
    assert!(
        !String::from_utf8_lossy(&out.stdout).contains("installed"),
        "{out:?}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), odd);
}

#[test]
fn uninstall_leaves_a_file_without_our_hooks_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let d = private_dir();
    let file = d.path().join("settings.json");
    std::fs::write(&file, OTHER).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let out = hooks(&["uninstall"], d.path());
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        OTHER,
        "reformatted"
    );
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644);
    assert!(
        !d.path().join("settings.json.bak").exists(),
        "left a backup"
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("not installed"),
        "{out:?}"
    );
}

#[test]
fn install_writes_through_a_symlinked_settings_file() {
    // Settings kept in a dotfiles repo and linked into the Claude folder.
    let d = private_dir();
    let (claude, dotfiles) = (d.path().join("claude"), d.path().join("dotfiles"));
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::create_dir_all(&dotfiles).unwrap();
    std::fs::write(dotfiles.join("settings.json"), OTHER).unwrap();
    std::os::unix::fs::symlink(dotfiles.join("settings.json"), claude.join("settings.json"))
        .unwrap();
    for action in ["install", "uninstall", "install"] {
        let out = hooks(&[action], &claude);
        assert!(out.status.success(), "{action}: {out:?}");
        let link = std::fs::symlink_metadata(claude.join("settings.json")).unwrap();
        assert!(
            link.file_type().is_symlink(),
            "{action} replaced the link with a file"
        );
    }
    assert!(
        settings(&dotfiles)["hooks"]["Stop"].is_array(),
        "the linked file was not updated"
    );
}

#[test]
fn codex_hook_reports_and_chains() {
    let s = Server::start();
    let pane = s.pane();
    let out_dir = private_dir();
    let got = out_dir.path().join("got");
    let payload =
        json!({"type": "agent-turn-complete", "thread-id": "th-9", "cwd": "/tmp"}).to_string();
    // The chained program gets its own arguments and then Codex's JSON.
    let script = format!("printf '%s|%s' \"$1\" \"$2\" > '{}'", got.display());
    let o = Command::new(CLI)
        .args([
            "hook", "codex", "/bin/sh", "-c", &script, "sh", "first", &payload,
        ])
        .env("ZETTY_SERVER_DIR", s.dir.path())
        .env("ZETTY_PANE", &pane)
        .env_remove("CODEX_HOME")
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    let agent = s.agent(&pane);
    assert_eq!(agent["state"], "idle", "{agent}");
    assert_eq!(agent["harness"], "codex");
    assert_eq!(agent["session"], "th-9");
    assert_eq!(
        std::fs::read_to_string(&got).unwrap(),
        format!("first|{payload}")
    );
    // With nothing to chain, and outside a pane, it only succeeds.
    let o = Command::new(CLI)
        .args(["hook", "codex", &payload])
        .env("ZETTY_SERVER_DIR", "/nonexistent/zetty-test")
        .env_remove("ZETTY_PANE")
        .output()
        .unwrap();
    assert!(
        o.status.success() && o.stdout.is_empty() && o.stderr.is_empty(),
        "{o:?}"
    );
}

#[test]
fn install_from_an_installed_version_names_current_not_the_version() {
    // install.sh's layout: versions/<v>/bin, with current -> versions/<v>.
    let root = private_dir();
    let bin = root.path().join("versions/0.1.0/bin");
    std::fs::create_dir_all(&bin).unwrap();
    // Copied by cp: a copy this process writes is open for writing in any
    // test's child forked meanwhile, and Linux refuses to run it (ETXTBSY).
    let copied = Command::new("cp")
        .arg(CLI)
        .arg(bin.join("zetty-rs"))
        .status()
        .unwrap();
    assert!(copied.success());
    std::os::unix::fs::symlink("versions/0.1.0", root.path().join("current")).unwrap();
    let d = private_dir();
    let out = Command::new(root.path().join("current/bin/zetty-rs"))
        .args(["hooks", "install", "--claude-dir"])
        .arg(d.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let command = settings(d.path())["hooks"]["Stop"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .to_owned();
    let stable = root
        .path()
        .canonicalize()
        .unwrap()
        .join("current/bin/zetty-rs");
    assert!(
        command.contains(&stable.display().to_string()),
        "{command} does not name {}",
        stable.display()
    );
    assert!(!command.contains("versions/"), "{command}");
}

#[test]
fn install_keeps_the_settings_files_mode_and_leaves_nothing_beside_it() {
    use std::os::unix::fs::PermissionsExt;
    let d = private_dir();
    let file = d.path().join("settings.json");
    std::fs::write(&file, OTHER).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    for verb in ["install", "uninstall", "install"] {
        let out = hooks(&[verb], d.path());
        assert!(out.status.success(), "{out:?}");
    }
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644, "{mode:o}");
    let names: Vec<String> = std::fs::read_dir(d.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["settings.json"], "left beside it");
    // A new one is an ordinary file too, not a private one.
    let fresh = private_dir();
    assert!(hooks(&["install"], fresh.path()).status.success());
    let mode = std::fs::metadata(fresh.path().join("settings.json"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_ne!(mode, 0o600, "{mode:o}");
}
