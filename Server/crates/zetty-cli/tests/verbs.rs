//! The command's shape: `zetty`'s verbs on top, raw sessions under `session`.

mod common;

use common::*;

#[test]
fn help_anywhere_never_acts() {
    let s = Server::start();
    ok(s.run(&[
        "session", "new", "--name", "k", "--", "sh", "-c", "sleep 60",
    ]));
    let help = ok(s.run(&["session", "kill", "k", "--help"]));
    assert!(help.contains("Usage"), "{help}");
    let listed = ok(s.run(&["session", "list"]));
    assert!(
        listed.contains("sleep 60"),
        "the session was killed: {listed}"
    );
}

#[test]
fn the_top_level_names_zettys_verbs() {
    let help = ok(std::process::Command::new(CLI)
        .arg("--help")
        .output()
        .unwrap());
    assert!(
        help.contains("session") && help.contains("servers"),
        "{help}"
    );
}

/// An edit applied through the server's API.
fn edit(s: &Server, e: serde_json::Value) -> serde_json::Value {
    let mut c = zettyd::client::Conn::connect(&s.socket(), "test").unwrap();
    match c.request(zetty_proto::Msg::Edit { edit: e }).unwrap() {
        zetty_proto::Msg::Edited { applied, .. } => applied,
        other => panic!("{other:?}"),
    }
}

/// A project with one tab, made through the server's edit API.
fn project(s: &Server, name: &str) -> String {
    let edit = |e: serde_json::Value| {
        let mut c = zettyd::client::Conn::connect(&s.socket(), "test").unwrap();
        match c.request(zetty_proto::Msg::Edit { edit: e }).unwrap() {
            zetty_proto::Msg::Edited { applied, .. } => applied,
            other => panic!("{other:?}"),
        }
    };
    let a = edit(
        serde_json::json!({"type": "new_project", "name": name, "root": "/tmp", "preserve": true}),
    );
    let p = a["project"].as_str().unwrap().to_owned();
    let a = edit(
        serde_json::json!({"type": "new_tab", "project": p, "cwd": "/tmp", "owner": "server"}),
    );
    a["created"][0]["id"].as_str().unwrap().to_owned()
}

#[test]
fn status_prints_the_apps_tree() {
    let s = Server::start();
    let pane = project(&s, "alpha");
    let out = ok(s.run(&["status"]));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "○ alpha", "{out}");
    assert!(lines[1].starts_with("    "), "a tab, indented: {out}");
    // The program in front may show between them while the shell starts.
    let line = lines[2];
    assert!(
        line.starts_with(&format!("      {}  ", &pane[..8])) && line.ends_with("  — /tmp"),
        "{out}"
    );
    let json: serde_json::Value = serde_json::from_str(&ok(s.run(&["status", "--json"]))).unwrap();
    assert_eq!(json["projects"][0]["tabs"][0]["panes"][0]["id"], &pane[..8]);
}

/// A server whose panes run a plain `sh`, so nothing a login shell prints
/// gets in the way.
fn plain() -> Server {
    Server::start_env(&[("SHELL", "/bin/sh"), ("PS1", "$ ")])
}

/// Waits for the pane's screen to hold a line equal to `line`.
fn screen_shows(s: &Server, pane: &str, line: &str) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let shown = stdout(&s.run(&["capture", "--pane", &pane[..8]]));
        if shown.lines().any(|l| l.trim_end() == line) {
            return shown;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no line {line:?} in:\n{shown}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[test]
fn send_types_text_keys_and_enter() {
    let s = plain();
    let pane = project(&s, "send");
    // "echo abcX", then Backspace removes the X, then Enter runs it.
    ok(s.run(&[
        "send",
        "--pane",
        &pane[..8],
        "echo",
        "abcX",
        "--key",
        "BSpace",
        "--enter",
    ]));
    screen_shows(&s, &pane, "abc");
    let o = s.run(&["send", "--pane", &pane[..8], "--key", "F13"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("unknown key"),
        "{o:?}"
    );
}

#[test]
fn send_wakes_a_hibernated_pane() {
    let s = plain();
    let pane = project(&s, "sleepy");
    let status: serde_json::Value =
        serde_json::from_str(&ok(s.run(&["status", "--json"]))).unwrap();
    let id = status["projects"][0]["id"].as_str().unwrap().to_owned();
    edit(
        &s,
        serde_json::json!({"type": "set_hibernated", "project": id, "hibernated": true}),
    );
    ok(s.run(&["send", "--pane", &pane[..8], "echo", "woke", "--enter"]));
    screen_shows(&s, &pane, "woke");
}

#[test]
fn capture_lines_tails() {
    let s = plain();
    let pane = project(&s, "tail");
    ok(s.run(&[
        "send",
        "--pane",
        &pane[..8],
        "printf",
        "'l1\\nl2\\nl3\\n'",
        "--enter",
    ]));
    screen_shows(&s, &pane, "l3");
    let tail = ok(s.run(&["capture", "--pane", &pane[..8], "--lines", "2"]));
    let lines: Vec<&str> = tail.trim_end_matches('\n').lines().collect();
    assert_eq!(lines.len(), 2, "{tail:?}");
    assert_eq!(lines[0], "l3", "{tail:?}");
}
