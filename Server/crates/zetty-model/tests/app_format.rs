//! The app's project format, read and written. The fixture is the one the
//! app's own types decode (`Tests/ZettyCoreTests/ServerAppFormatTests.swift`).

use std::collections::BTreeMap;

use serde_json::Value;
use zetty_model::app_format::{AppProject, export, import};
use zetty_model::{Dir, Elsewhere, Node, Owner};
use zetty_model::{Id, Project};

const FIXTURE: &str =
    include_str!("../../../../Tests/ZettyCoreTests/Fixtures/app-format/project.json");

fn app() -> AppProject {
    serde_json::from_str(FIXTURE).unwrap()
}

fn id(uuid: &str) -> Id {
    Id::parse(&uuid.replace('-', "").to_lowercase()).unwrap()
}

fn imported() -> Project {
    import(&app(), &BTreeMap::new(), None).unwrap()
}

#[test]
fn imports_the_fixture() {
    let p = imported();
    assert_eq!(p.id, id("6F1C2A90-3B4D-4E5F-8A7B-9C0D1E2F3A4B"));
    assert_eq!(p.name, "thing");
    assert_eq!(p.root, "/Users/me/code/thing");
    assert!(p.preserve);
    assert!(!p.hibernated);
    assert_eq!(p.tabs.len(), 2);
    assert_eq!(p.tabs[0].id, id("11111111-2222-4333-8444-555555555555"));
    assert_eq!(p.tabs[0].title, "editor");
    // The app's "vertical" divider lays panes side by side: Dir::Horizontal.
    let Node::Split {
        dir,
        ratio,
        first,
        second,
    } = &p.tabs[0].root
    else {
        panic!("not a split")
    };
    assert_eq!(*dir, Dir::Horizontal);
    assert_eq!(*ratio, 0.62);
    let Node::Pane(a) = first.as_ref() else {
        panic!()
    };
    assert_eq!(a.id, id("AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE"));
    assert_eq!(a.cwd, "/Users/me/code/thing/src", "where the pane is now");
    assert_eq!(a.account, None, "@default is no account");
    assert_eq!(a.session, format!("p-{}", &a.id.to_string()[..12]));
    assert_eq!(a.owner, Owner::Server);
    assert_eq!(a.agent, None);
    let Node::Split {
        dir, first, second, ..
    } = second.as_ref()
    else {
        panic!()
    };
    assert_eq!(
        *dir,
        Dir::Vertical,
        "the app's horizontal divider stacks them"
    );
    let Node::Pane(b) = first.as_ref() else {
        panic!()
    };
    assert_eq!(b.cwd, "/Users/me/code/thing");
    assert_eq!(b.account.as_deref(), Some("claude-work"));
    let Node::Pane(c) = second.as_ref() else {
        panic!()
    };
    assert_eq!(
        c.account, None,
        "runningAccountID is not how the pane was started"
    );
}

#[test]
fn panes_named_elsewhere_are_marked() {
    let zmx = Elsewhere::Zmx {
        session: "zetty-aaaaaaaa".into(),
        binary: "/Applications/zetty.app/Contents/MacOS/zmx".into(),
    };
    let marks = BTreeMap::from([
        (id("AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE"), zmx.clone()),
        (id("DDDDDDDD-EEEE-4FFF-8000-111111111111"), Elsewhere::App),
    ]);
    let p = import(&app(), &marks, None).unwrap();
    let panes: Vec<_> = p.tabs.iter().flat_map(|t| t.root.panes()).collect();
    assert_eq!(panes[0].elsewhere, Some(zmx));
    assert_eq!(panes[1].elsewhere, None);
    assert_eq!(panes[3].elsewhere, Some(Elsewhere::App));
}

#[test]
fn a_project_that_does_not_preserve_is_the_clients() {
    let mut a = app();
    a.preserve_sessions = false;
    let p = import(&a, &BTreeMap::new(), Some("tok")).unwrap();
    for pane in p.tabs.iter().flat_map(|t| t.root.panes()) {
        assert_eq!(pane.owner, Owner::Client("tok".into()));
    }
}

#[test]
fn export_then_import_is_the_same_project() {
    let first = imported();
    let json = serde_json::to_string(&export(&first)).unwrap();
    let back: AppProject = serde_json::from_str(&json).unwrap();
    assert_eq!(import(&back, &BTreeMap::new(), None).unwrap(), first);
}

#[test]
fn export_writes_swifts_encoding() {
    let v: Value = serde_json::to_value(export(&imported())).unwrap();
    assert_eq!(v["id"], "6F1C2A90-3B4D-4E5F-8A7B-9C0D1E2F3A4B");
    assert_eq!(v["rootPath"], "/Users/me/code/thing");
    assert_eq!(v["preserveSessions"], true);
    assert_eq!(v["isHibernated"], false);
    let tab = &v["sessions"][0]["tabs"][0];
    assert_eq!(tab["id"], "11111111-2222-4333-8444-555555555555");
    let split = &tab["layout"]["root"]["split"];
    assert_eq!(split["direction"], "vertical");
    assert_eq!(split["ratio"], 0.62, "no f32 drift: {}", split["ratio"]);
    let leaf = &split["first"]["leaf"]["_0"];
    assert_eq!(leaf["id"], "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE");
    assert_eq!(leaf["fileTreeVisible"], false);
    assert_eq!(
        split["second"]["split"]["first"]["leaf"]["_0"]["accountID"],
        "claude-work"
    );
    assert_eq!(split["second"]["split"]["direction"], "horizontal");
}

#[test]
fn a_project_without_sessions_imports_with_no_tabs() {
    let a: AppProject = serde_json::from_str(
        r#"{"id":"6F1C2A90-3B4D-4E5F-8A7B-9C0D1E2F3A4B","name":"n","rootPath":"/r"}"#,
    )
    .unwrap();
    let p = import(&a, &BTreeMap::new(), None).unwrap();
    assert!(p.tabs.is_empty());
    assert!(!p.preserve, "the app's default");
}

#[test]
fn unknown_keys_are_ignored_and_a_bad_id_is_refused() {
    let mut v: Value = serde_json::from_str(FIXTURE).unwrap();
    v["fromANewerApp"] = Value::Bool(true);
    v["sessions"][0]["tabs"][1]["layout"]["root"]["leaf"]["_0"]["newKey"] = 7.into();
    let a: AppProject = serde_json::from_value(v.clone()).unwrap();
    assert!(import(&a, &BTreeMap::new(), None).is_ok());
    v["sessions"][0]["tabs"][1]["layout"]["root"]["leaf"]["_0"]["id"] = "not-a-uuid".into();
    let a: AppProject = serde_json::from_value(v).unwrap();
    let e = import(&a, &BTreeMap::new(), None).unwrap_err();
    assert!(e.contains("not-a-uuid"), "{e}");
}

/// The app keeps where a pane started (`workingDir`) apart from where it is
/// now (`currentDirectory`); a project that went to the server and back
/// keeps both, not the second in place of the first.
#[test]
fn export_keeps_where_a_pane_started_and_where_it_is() {
    let v: Value = serde_json::to_value(export(&imported())).unwrap();
    let split = &v["sessions"][0]["tabs"][0]["layout"]["root"]["split"];
    let a = &split["first"]["leaf"]["_0"];
    assert_eq!(a["workingDir"], "/Users/me/code/thing");
    assert_eq!(a["currentDirectory"], "/Users/me/code/thing/src");
    // One that never reported a folder has none.
    let b = &split["second"]["split"]["first"]["leaf"]["_0"];
    assert_eq!(b["workingDir"], "/Users/me/code/thing");
    assert!(b.get("currentDirectory").is_none(), "{b}");
}

/// A pane with no account runs under the default login, which the app
/// stamps as `@default` (nil is only an old pane's, read the same way).
#[test]
fn export_writes_no_account_as_the_apps_default() {
    let v: Value = serde_json::to_value(export(&imported())).unwrap();
    let split = &v["sessions"][0]["tabs"][0]["layout"]["root"]["split"];
    assert_eq!(split["first"]["leaf"]["_0"]["accountID"], "@default");
    assert_eq!(
        split["second"]["split"]["first"]["leaf"]["_0"]["accountID"],
        "claude-work"
    );
}

/// The app keeps a ratio as a Double; the server keeps every digit too.
#[test]
fn a_ratio_keeps_every_digit_through_the_server() {
    let mut v: Value = serde_json::from_str(FIXTURE).unwrap();
    v["sessions"][0]["tabs"][0]["layout"]["root"]["split"]["ratio"] =
        serde_json::json!(0.123456789012345);
    let a: AppProject = serde_json::from_value(v).unwrap();
    let out: Value =
        serde_json::to_value(export(&import(&a, &BTreeMap::new(), None).unwrap())).unwrap();
    assert_eq!(
        out["sessions"][0]["tabs"][0]["layout"]["root"]["split"]["ratio"],
        0.123456789012345
    );
}

const EXPORTED: &str = "../../../Tests/ZettyCoreTests/Fixtures/app-format/exported.json";

/// The fixture the app's own types decode (`serverExportDecodesAsAProject`
/// in `ServerAppFormatTests.swift`) is what export writes now.
/// `ZETTY_WRITE_FIXTURES=1` writes it again after a change to export.
#[test]
fn the_exported_fixture_is_what_export_writes() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(EXPORTED);
    let now = serde_json::to_value(export(&imported())).unwrap();
    if std::env::var_os("ZETTY_WRITE_FIXTURES").is_some() {
        let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
    }
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved, now,
        "export changed: write the fixture again with ZETTY_WRITE_FIXTURES=1"
    );
}

// A project's `auto-hibernate` override lives in the app's project settings
// file, not its workspace entry; the app adds it to the copy it sends, and
// zettyd's hibernate-after honors it.
#[test]
fn the_auto_hibernate_override_comes_with_the_project() {
    let mut json: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(imported().auto_hibernate, None, "no override: the default");
    json["autoHibernate"] = serde_json::json!(false);
    let app: AppProject = serde_json::from_value(json).unwrap();
    let p = import(&app, &BTreeMap::new(), None).unwrap();
    assert_eq!(p.auto_hibernate, Some(false));
}

// A project's environment (Project Settings → Environment) lives in the
// app's settings too; the app adds it to the copy it sends, so the panes
// zettyd starts itself (a wake, a reboot) get what the app's would.
#[test]
fn the_project_environment_comes_with_the_project() {
    let mut json: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    assert!(imported().env.is_empty(), "none set: none sent");
    json["env"] = serde_json::json!({"API_BASE": "http://localhost:8000"});
    let app: AppProject = serde_json::from_value(json).unwrap();
    let p = import(&app, &BTreeMap::new(), None).unwrap();
    assert_eq!(
        p.env.get("API_BASE").map(String::as_str),
        Some("http://localhost:8000")
    );
    assert!(
        export(&p).env.is_empty(),
        "the app, its source, is never sent it back"
    );
}
