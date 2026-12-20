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
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("no folder"),
        "{o:?}"
    );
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

/// Starts `sleep 30` in the pane and waits until status shows it in front.
fn make_busy(s: &Server, pane: &str) {
    ok(s.run(&["send", "--pane", &pane[..8], "sleep", "30", "--enter"]));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let st: Value = serde_json::from_str(&ok(s.run(&["status", "--json"]))).unwrap();
        let shown = st["projects"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|p| p["tabs"].as_array().unwrap().iter())
            .flat_map(|t| t["panes"].as_array().unwrap().iter())
            .any(|p| p["id"] == pane[..8] && p["tool"] == "sleep");
        if shown {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "sleep never showed: {st}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn pane_count(s: &Server) -> usize {
    let ws = workspace(s);
    ws["projects"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|p| p["tabs"].as_array().unwrap().iter())
        .map(|t| t.to_string().matches("\"session\"").count())
        .sum()
}

#[test]
fn close_refuses_a_busy_pane() {
    let s = plain();
    let pane = project(&s, "a");
    make_busy(&s, &pane);
    let o = s.run(&["close", "--pane", &pane[..8]]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert_eq!(
        String::from_utf8_lossy(&o.stderr).trim(),
        format!(
            "zetty-rs: 1 busy pane: {} (sleep) — pass --force to close it anyway",
            &pane[..8]
        )
    );
    assert_eq!(pane_count(&s), 1);
}

#[test]
fn close_force_ends_it() {
    let s = plain();
    let pane = project(&s, "a");
    make_busy(&s, &pane);
    ok(s.run(&["close", "--pane", &pane[..8], "--force"]));
    assert_eq!(pane_count(&s), 0);
    let session = format!("p-{}", &pane[..12]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while ok(s.run(&["session", "list"])).contains(&session) {
        assert!(std::time::Instant::now() < deadline, "{session} still runs");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[test]
fn close_tab_closes_every_pane() {
    let s = plain();
    let pane = project(&s, "a");
    let other = id(ok(s.run(&["split", "--pane", &pane[..8]])));
    assert_eq!(pane_count(&s), 2);
    prompt_drawn(&s, &pane);
    prompt_drawn(&s, &other);
    ok(s.run(&["close", "--pane", &pane[..8], "--tab"]));
    assert_eq!(pane_count(&s), 0);
    assert!(
        workspace(&s)["projects"][0]["tabs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn remove_project_refuses_then_forces() {
    let s = plain();
    project(&s, "keep");
    let other = project(&s, "gone");
    make_busy(&s, &other);
    let o = s.run(&["remove-project", "GONE"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("1 busy pane"),
        "{o:?}"
    );
    ok(s.run(&["remove-project", "gone", "--force"]));
    let names: Vec<String> = workspace(&s)["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["keep"]);
    let o = s.run(&["remove-project", "nope"]);
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("no project named"),
        "{o:?}"
    );
}

#[test]
fn a_projects_folder_is_kept_without_dots() {
    let s = plain();
    let tmp = private_dir("nd");
    let inner = tmp.path().join("inner");
    std::fs::create_dir(&inner).unwrap();
    // `add-project .` and `add-project ..`, as typed in a folder.
    ok(s.cli()
        .current_dir(&inner)
        .args(["add-project", ".", "--name", "here"])
        .output()
        .unwrap());
    ok(s.cli()
        .current_dir(&inner)
        .args(["add-project", "..", "--name", "up"])
        .output()
        .unwrap());
    let ws = workspace(&s);
    let root = |name: &str| {
        ws["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap()["root"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // The CLI makes a relative path absolute from its working directory,
    // which macOS reports with /tmp resolved to /private/tmp.
    let real = |p: &std::path::Path| p.canonicalize().unwrap().to_str().unwrap().to_owned();
    assert_eq!(root("here"), real(&inner));
    assert_eq!(root("up"), real(tmp.path()));
}

#[test]
fn same_named_projects_are_listed_not_the_first_taken() {
    let s = plain();
    project(&s, "twin");
    project(&s, "Twin");
    let ids: Vec<String> = workspace(&s)["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect();
    for verb in [&["remove-project", "twin"][..], &["hibernate", "twin"]] {
        let o = s.run(verb);
        assert_eq!(o.status.code(), Some(1), "{o:?}");
        let e = String::from_utf8_lossy(&o.stderr);
        assert!(e.contains("2 projects are named \"twin\""), "{e}");
        assert!(ids.iter().all(|id| e.contains(id.as_str())), "{e}");
    }
    assert_eq!(workspace(&s)["projects"].as_array().unwrap().len(), 2);
    // An id names one.
    ok(s.run(&["remove-project", &ids[0]]));
    let left = workspace(&s)["projects"].as_array().unwrap().clone();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["id"], ids[1].as_str());
}
