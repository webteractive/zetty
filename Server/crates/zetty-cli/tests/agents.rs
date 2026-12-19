//! hibernate, wake, restart-agent, accounts and run from the command line.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use common::*;
use serde_json::{Value, json};
use zetty_proto::Msg;

fn conn(s: &Server) -> zettyd::client::Conn {
    zettyd::client::Conn::connect(&s.socket(), "test").unwrap()
}

fn status(s: &Server) -> Value {
    serde_json::from_str(&ok(s.run(&["status", "--json"]))).unwrap()
}

/// Has the pane's agent report conversation conv-1, and waits until the
/// server keeps it.
fn agent_reports(s: &Server, pane: &str, state: &str) {
    let report = json!({"pane": pane, "harness": "claude", "state": state, "at": 1.0,
                        "session": "conv-1", "cwd": "/tmp", "config": ""});
    assert!(matches!(
        conn(s).request(Msg::AgentReport { report }).unwrap(),
        Msg::Reported
    ));
}

fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn hibernate_ends_sessions_keeps_layout() {
    let s = plain();
    let pane = project(&s, "a");
    ok(s.run(&["hibernate", "A"]));
    let st = status(&s);
    assert_eq!(st["projects"][0]["hibernated"], true);
    assert_eq!(st["projects"][0]["tabs"][0]["panes"][0]["id"], &pane[..8]);
    let session = format!("p-{}", &pane[..12]);
    wait("the session to end", || {
        !ok(s.run(&["session", "list"])).contains(&session)
    });
    let o = s.run(&["wake", "a"]);
    ok(o);
    wait("the session to start", || {
        ok(s.run(&["session", "list"])).contains(&session)
    });
}

#[test]
fn hibernate_refuses_an_agent_pane() {
    let s = plain();
    let pane = project(&s, "a");
    ok(s.run(&["send", "--pane", &pane[..8], "sleep", "30", "--enter"]));
    agent_reports(&s, &pane, "running");
    wait("the program to be in front", || {
        status(&s)["projects"][0]["tabs"][0]["panes"][0]["tool"] == "sleep"
    });
    let o = s.run(&["hibernate", "a"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("1 busy pane"),
        "{o:?}"
    );
    let o = s.run(&["hibernate", "a", "--force"]);
    let note = String::from_utf8_lossy(&o.stderr).into_owned();
    ok(o);
    assert_eq!(note.matches("resume").count(), 1, "said once: {note}");
    assert_eq!(status(&s)["projects"][0]["hibernated"], true);
    // --no-handoff keeps quiet.
    ok(s.run(&["wake", "a", "--shell"]));
    agent_reports(&s, &pane, "idle");
    let o = s.run(&["hibernate", "a", "--force", "--no-handoff"]);
    assert!(o.stderr.is_empty(), "{o:?}");
}

#[test]
fn wake_shell_starts_no_agent() {
    let s = plain();
    let pane = project(&s, "a");
    agent_reports(&s, &pane, "idle");
    ok(s.run(&["hibernate", "a"]));
    let out = ok(s.run(&["wake", "a", "--shell"]));
    assert!(!out.contains("resum"), "{out}");
    let o = s.run(&["wake", "a"]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("not hibernated"),
        "{o:?}"
    );
}

#[test]
fn restart_agent_refuses_a_running_turn() {
    let s = plain();
    let pane = project(&s, "a");
    agent_reports(&s, &pane, "running");
    let o = s.run(&["restart-agent", "--pane", &pane[..8]]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("pass --force to restart it anyway"),
        "{o:?}"
    );
}

#[test]
fn run_execs_the_accounts_harness() {
    let s = plain();
    let tmp = private_dir("ra");
    let cfg = tmp.path().join("work-claude");
    std::fs::create_dir(&cfg).unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        "#!/bin/sh\necho \"fake-claude args=$* cfg=$CLAUDE_CONFIG_DIR\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let added = conn(&s)
        .request(Msg::AddAccount {
            harness: "claude".into(),
            name: "Work".into(),
            config_dir: cfg.display().to_string(),
        })
        .unwrap();
    assert!(matches!(added, Msg::Accounts { .. }), "{added:?}");
    let listed = ok(s.run(&["accounts"]));
    assert!(
        listed.contains("Work") && listed.contains("claude"),
        "{listed}"
    );
    let json: Value = serde_json::from_str(&ok(s.run(&["accounts", "--json"]))).unwrap();
    assert_eq!(json["accounts"][0]["name"], "Work");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let out = ok(s
        .cli()
        .env("PATH", &path)
        .args(["run", "work", "--model", "x"])
        .output()
        .unwrap());
    assert_eq!(
        out.trim(),
        format!("fake-claude args=--model x cfg={}", cfg.display())
    );
    let o = s
        .cli()
        .env("PATH", &path)
        .args(["run", "nobody"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("no account named"),
        "{o:?}"
    );
}

#[test]
fn a_project_name_cannot_write_escapes_to_the_terminal() {
    let s = plain();
    let evil = "a\u{1b}]52;c;aGk=\u{7}\u{9b}31m";
    project(&s, evil);
    ok(s.run(&["hibernate", evil, "--force"]));
    let woke = ok(s.run(&["wake", evil]));
    assert!(woke.starts_with("Woke a?]52;c;aGk=??31m"), "{woke:?}");
    assert!(
        !woke.chars().any(|c| c.is_control() && c != '\n'),
        "{woke:?}"
    );
}
