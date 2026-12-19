//! Tabs, splits and projects from the command line.

mod common;

use common::*;
use serde_json::Value;

fn workspace(s: &Server) -> Value {
    let mut c = zettyd::client::Conn::connect(&s.socket(), "test").unwrap();
    match c.request(zetty_proto::Msg::GetWorkspace).unwrap() {
        zetty_proto::Msg::WorkspaceState { workspace } => workspace,
        other => panic!("{other:?}"),
    }
}

fn id(out: String) -> String {
    let id = out.trim().to_owned();
    assert!(
        id.len() == 8 && id.chars().all(|c| c.is_ascii_hexdigit()),
        "{out:?}"
    );
    id
}

#[test]
fn new_tab_prints_a_pane_id_that_send_reaches() {
    let s = plain();
    project(&s, "a");
    // The only project is the default.
    let pane = id(ok(s.run(&["new-tab"])));
    ok(s.run(&["send", "--pane", &pane, "echo", "hello", "--enter"]));
    screen_shows(&s, &pane, "hello");
    // --focus needs an app; without one it is a warning, not a failure.
    let o = s.run(&["new-tab", "--project", "A", "--focus"]);
    id(ok(o.clone()));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("no Zetty app"),
        "{o:?}"
    );
    assert_eq!(
        workspace(&s)["projects"][0]["tabs"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn new_tab_with_several_projects_needs_one_named() {
    let s = plain();
    project(&s, "a");
    project(&s, "b");
    let o = s.run(&["new-tab"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("--project"),
        "{o:?}"
    );
    let o = s.run(&["new-tab", "--project", "nope"]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("no project named"),
        "{o:?}"
    );
}

#[test]
fn split_horizontal() {
    let s = plain();
    let pane = project(&s, "a");
    // As in the app: side by side by default, --horizontal stacks them.
    id(ok(s.run(&["split", "--pane", &pane[..8]])));
    let root = &workspace(&s)["projects"][0]["tabs"][0]["root"];
    assert_eq!(root["split"]["dir"], "horizontal", "{root}");
    let stacked = id(ok(s.run(&["split", "--pane", &pane[..8], "--horizontal"])));
    let root = &workspace(&s)["projects"][0]["tabs"][0]["root"];
    assert_eq!(root["split"]["first"]["split"]["dir"], "vertical", "{root}");
    // break gives a split pane a tab of its own, right after.
    assert_eq!(id(ok(s.run(&["break", "--pane", &stacked]))), stacked);
    let tabs = workspace(&s)["projects"][0]["tabs"].clone();
    assert_eq!(tabs.as_array().unwrap().len(), 2);
    assert_eq!(
        tabs[1]["root"]["pane"]["id"].as_str().unwrap()[..8],
        stacked
    );
    let o = s.run(&["break", "--pane", &stacked]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("only pane"),
        "{o:?}"
    );
}

#[test]
fn new_project_with_git() {
    let s = plain();
    let tmp = private_dir("np");
    let path = tmp.path().join("fresh");
    let pane = id(ok(s.run(&["new-project", path.to_str().unwrap(), "--git"])));
    assert!(path.join(".git").is_dir());
    let p = &workspace(&s)["projects"][0];
    assert_eq!(p["name"], "fresh");
    assert_eq!(
        p["tabs"][0]["root"]["pane"]["id"].as_str().unwrap()[..8],
        pane
    );
    // add-project takes a folder that is there, and names it as given.
    let there = tmp.path().join("there");
    std::fs::create_dir(&there).unwrap();
    id(ok(s.run(&[
        "add-project",
        there.to_str().unwrap(),
        "--name",
        "Named",
    ])));
    assert_eq!(workspace(&s)["projects"][1]["name"], "Named");
    let o = s.run(&["add-project", tmp.path().join("missing").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2), "not found: {o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("no folder"), "{o:?}");
}

#[test]
fn new_project_refuses_an_existing_dir() {
    let s = plain();
    let tmp = private_dir("np");
    let o = s.run(&["new-project", tmp.path().to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("already exists"),
        "{o:?}"
    );
    assert!(workspace(&s)["projects"].as_array().unwrap().is_empty());
}

#[test]
fn an_unknown_account_is_an_error() {
    let s = plain();
    project(&s, "a");
    let o = s.run(&["new-tab", "--account", "nobody"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("no account named"),
        "{o:?}"
    );
    assert_eq!(
        workspace(&s)["projects"][0]["tabs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
