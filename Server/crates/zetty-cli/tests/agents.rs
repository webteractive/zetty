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
    let report = json!({"pane": pane, "harness": "claude", "state": state, "at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64(),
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
    prompt_drawn(&s, &pane);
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

/// A stand-in Claude: a script named `claude`, which is what the pane's
/// front reads as (an interpreter's tool is its script).
fn fake_claude(s: &Server) -> String {
    let path = s.dir.path().join("claude");
    std::fs::write(&path, "#!/usr/bin/perl\nsleep 60;\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path.display().to_string()
}

// B1: an idle Claude's conversation is handed off, so hibernate needs no
// --force for it; a working one is still busy.
#[test]
fn hibernate_spares_an_idle_claude() {
    let s = plain();
    let pane = project(&s, "a");
    prompt_drawn(&s, &pane);
    let claude = fake_claude(&s);
    ok(s.run(&["send", "--pane", &pane[..8], &claude, "--enter"]));
    wait("Claude to be in front", || {
        status(&s)["projects"][0]["tabs"][0]["panes"][0]["tool"] == "claude"
    });
    agent_reports(&s, &pane, "running");
    let o = s.run(&["hibernate", "a"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("1 busy pane: "),
        "{o:?}"
    );
    agent_reports(&s, &pane, "idle");
    ok(s.run(&["hibernate", "a"]));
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
    prompt_drawn(&s, &pane);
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

/// A server whose panes run `sh -i` with a fake `claude` first on PATH: it
/// prints how it was called, then echoes what it reads, staying in front.
fn agent_server(tmp: &std::path::Path) -> Server {
    let bin = tmp.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        // Slow to draw, as a real agent under load: in front at once, its
        // first output a moment later. Perl, so the probe names it claude
        // (`perl …/claude`), as it does a real agent's front.
        "#!/usr/bin/perl\n$| = 1;\nsleep 1;\nprint \"fake-claude args=@ARGV\\n\";\nwhile (<STDIN>) {}\n",
    )
    .unwrap();
    let shell = tmp.join("shell");
    std::fs::write(
        &shell,
        format!(
            "#!/bin/sh\nPATH='{}':$PATH; export PATH; PS1='$ '; export PS1; exec /bin/sh -i\n",
            bin.display()
        ),
    )
    .unwrap();
    for f in [&claude, &shell] {
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    Server::start_env(&[
        ("SHELL", shell.to_str().unwrap()),
        ("ZETTY_PROBE_SECS", "1"),
    ])
}

#[test]
fn send_to_a_hibernated_agent_pane_resumes_it_first() {
    let tmp = private_dir("sa");
    let s = agent_server(tmp.path());
    let pane = project(&s, "a");
    // A pane wakes its agent only from a handoff (W1): the agent is in
    // front, and its conversation compacted already, so hibernate files one.
    ok(s.run(&["send", "--pane", &pane[..8], "claude", "--enter"]));
    wait("the agent to start", || {
        ok(s.run(&["capture", "--pane", &pane[..8]])).contains("fake-claude args=")
    });
    let transcript = s.dir.path().join("home/.claude/projects/-tmp/conv-1.jsonl");
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(
        &transcript,
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n\
         {\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[]}}\n\
         {\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n",
    )
    .unwrap();
    agent_reports(&s, &pane, "running");
    wait("the conversation to be kept", || {
        status(&s).to_string().contains("conv-1") || kept(&s, &pane)
    });
    ok(s.run(&["hibernate", "a", "--force"]));
    wait("the project to be put away", || {
        status(&s)["projects"][0]["hibernated"] == true
    });
    ok(s.run(&["send", "--pane", &pane[..8], "hello-agent", "--enter"]));
    let screen = ok(s.run(&["capture", "--pane", &pane[..8]]));
    let resumed = screen.find("fake-claude args=--resume conv-1");
    let typed = screen.rfind("hello-agent");
    assert!(
        matches!((resumed, typed), (Some(r), Some(t)) if r < t),
        "the text must reach the resumed agent: {screen}"
    );
    std::thread::sleep(Duration::from_secs(4));
    assert!(kept(&s, &pane), "send forgot the conversation");
}

/// Whether the server still keeps the pane's agent conversation.
fn kept(s: &Server, pane: &str) -> bool {
    match conn(s).request(Msg::GetWorkspace).unwrap() {
        Msg::WorkspaceState { workspace } => {
            let ws: zetty_model::Workspace = serde_json::from_value(workspace).unwrap();
            ws.panes()
                .any(|(_, _, p)| p.id.to_string() == pane && p.agent.is_some())
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn permissions_prints_a_row_per_grant() {
    let s = Server::start();
    let rows = ok(s.run(&["permissions"]));
    let json: Value = serde_json::from_str(&ok(s.run(&["permissions", "--json"]))).unwrap();
    assert_eq!(json["grants"].as_array().unwrap().len(), 3);
    // Only macOS has the grants; elsewhere the verb says so (found on Linux).
    if cfg!(target_os = "macos") {
        for title in ["Full Disk Access", "Accessibility", "Screen Recording"] {
            assert!(rows.contains(title), "{rows}");
        }
    } else {
        assert_eq!(json["supported"], false, "{json}");
        assert!(rows.contains("not macOS"), "{rows}");
    }
}

// `handoff` is the server's own: with no app attached it reaches the pane
// and answers in the core's words, not "no app".
#[test]
fn handoff_runs_without_an_app() {
    let s = plain();
    let pane = project(&s, "a");
    prompt_drawn(&s, &pane);
    let o = s.run(&["handoff", "--pane", &pane[..8]]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("No Claude or Codex is running in this pane."),
        "{err}"
    );
    let o = s.run(&["handoff", "--pane", &pane[..8], "--cancel"]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("no handoff is waiting"),
        "{o:?}"
    );
}
