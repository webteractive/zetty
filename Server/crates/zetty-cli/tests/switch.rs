//! Switching a project over from the app's format and back.

mod common;

use common::*;
use serde_json::Value;

const FIXTURE: &str =
    include_str!("../../../../Tests/ZettyCoreTests/Fixtures/app-format/project.json");

fn imported(s: &Server, zmx: bool) -> tempfile::TempDir {
    let dir = private_dir("zsw");
    let file = dir.path().join("project.json");
    std::fs::write(&file, FIXTURE).unwrap();
    let file = file.display().to_string();
    let mut args = vec!["import-project", file.as_str()];
    if zmx {
        args.extend(["--zmx", "/opt/zmx"]);
    }
    let out = ok(s.run(&args));
    assert_eq!(out, "imported thing: 4 panes, 2 tabs\n");
    dir
}

#[test]
fn import_project_reads_an_app_project_file() {
    let s = plain();
    let _f = imported(&s, false);
    let ws = match s
        .cli()
        .args(["status", "--json"])
        .output()
        .map(|o| serde_json::from_slice::<Value>(&o.stdout).unwrap())
    {
        Ok(v) => v,
        Err(e) => panic!("{e}"),
    };
    let p = &ws["projects"][0];
    assert_eq!(p["name"], "thing");
    assert_eq!(p["tabs"].as_array().unwrap().len(), 2);
    for pane in p["tabs"][0]["panes"].as_array().unwrap() {
        assert_eq!(pane["live"], true, "{pane}");
    }
    // Importing it again is refused, by name.
    let dir = private_dir("zsw");
    let file = dir.path().join("p.json");
    std::fs::write(&file, FIXTURE).unwrap();
    let o = s.run(&["import-project", &file.display().to_string()]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("already"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
fn send_to_a_zmx_pane_says_where_it_lives() {
    let s = plain();
    let _f = imported(&s, true);
    for args in [
        vec!["send", "--pane", "aaaaaaaa", "hi"],
        vec!["capture", "--pane", "aaaaaaaa"],
    ] {
        let o = s.run(&args);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            err.contains("pane aaaaaaaa lives in zmx") && err.contains("zetty-aaaaaaaa"),
            "{args:?}: {err}"
        );
    }
    let o = s.run(&["close", "--pane", "aaaaaaaa"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("in zmx"));
}

#[test]
fn status_marks_panes_elsewhere() {
    let s = plain();
    let _f = imported(&s, true);
    let out = ok(s.run(&["status"]));
    let a = out.lines().find(|l| l.contains("aaaaaaaa")).unwrap();
    assert!(a.contains("‹zmx›"), "{out}");
    // `--zmx` marks every pane: none of them is live here.
    assert!(a.contains("  -  "), "{out}");
    assert_eq!(out.matches("‹zmx›").count(), 4, "{out}");
}

#[test]
fn export_project_prints_the_app_format() {
    let s = plain();
    let _f = imported(&s, false);
    let out: Value = serde_json::from_str(&ok(s.run(&["export-project", "thing"]))).unwrap();
    assert_eq!(out["id"], "6F1C2A90-3B4D-4E5F-8A7B-9C0D1E2F3A4B");
    let split = &out["sessions"][0]["tabs"][0]["layout"]["root"]["split"];
    assert_eq!(split["direction"], "vertical");
    assert_eq!(split["ratio"], 0.62);
    assert_eq!(
        split["first"]["leaf"]["_0"]["id"],
        "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE"
    );
    // Still the server's until it is released.
    assert!(ok(s.run(&["status"])).contains("thing"));
    let released: Value =
        serde_json::from_str(&ok(s.run(&["export-project", "thing", "--release"]))).unwrap();
    assert_eq!(released["id"], out["id"]);
    assert!(!ok(s.run(&["status"])).contains("thing"));
    // Its sessions go on, under the server.
    let list = ok(s.run(&["session", "list"]));
    assert!(list.contains("p-bbbbbbbbcccc"), "{list}");
}
