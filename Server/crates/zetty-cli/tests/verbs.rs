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
