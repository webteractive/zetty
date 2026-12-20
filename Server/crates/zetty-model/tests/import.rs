//! `Edit::ImportProject` refuses what would break the workspace.

use std::collections::BTreeMap;

use serde_json::Value;
use zetty_model::app_format::{AppProject, import};
use zetty_model::{Edit, EditError, Node, RATIO_MAX, RATIO_MIN, Workspace};

const FIXTURE: &str =
    include_str!("../../../../Tests/ZettyCoreTests/Fixtures/app-format/project.json");

fn with(change: impl FnOnce(&mut Value)) -> Result<Workspace, EditError> {
    let mut v: Value = serde_json::from_str(FIXTURE).unwrap();
    change(&mut v);
    let app: AppProject = serde_json::from_value(v).unwrap();
    let project = import(&app, &BTreeMap::new(), None).unwrap();
    let mut ws = Workspace::default();
    ws.apply(Edit::ImportProject { project }).map(|_| ws)
}

fn split(v: &mut Value) -> &mut Value {
    &mut v["sessions"][0]["tabs"][0]["layout"]["root"]["split"]
}

#[test]
fn a_ratio_that_is_not_a_number_is_refused() {
    // JSON has no NaN (and a ratio is a Double): one comes only through
    // the model's own API.
    let app: AppProject = serde_json::from_str(FIXTURE).unwrap();
    let mut project = import(&app, &BTreeMap::new(), None).unwrap();
    let Node::Split { ratio, .. } = &mut project.tabs[0].root else {
        panic!()
    };
    *ratio = f64::NAN;
    let e = Workspace::default()
        .apply(Edit::ImportProject { project })
        .unwrap_err();
    assert!(matches!(e, EditError::Invalid(_)), "{e}");
}

#[test]
fn a_ratio_out_of_range_is_clamped_and_saves() {
    for (given, kept) in [(-3.0, RATIO_MIN), (1e39, RATIO_MAX)] {
        let ws = with(|v| split(v)["ratio"] = serde_json::json!(given)).unwrap();
        let Node::Split { ratio, .. } = &ws.projects[0].tabs[0].root else {
            panic!()
        };
        assert_eq!(*ratio, kept);
        let saved = serde_json::to_string(&ws).unwrap();
        assert!(serde_json::from_str::<Workspace>(&saved).is_ok());
    }
}

#[test]
fn a_pane_id_twice_in_one_import_is_refused() {
    let e = with(|v| {
        let a = split(v)["first"]["leaf"]["_0"]["id"].clone();
        v["sessions"][0]["tabs"][1]["layout"]["root"]["leaf"]["_0"]["id"] = a;
    })
    .unwrap_err();
    assert!(matches!(e, EditError::Exists(_)), "{e}");
}

#[test]
fn a_tab_id_twice_in_one_import_is_refused() {
    let e = with(|v| {
        let t = v["sessions"][0]["tabs"][0]["id"].clone();
        v["sessions"][0]["tabs"][1]["id"] = t;
    })
    .unwrap_err();
    assert!(matches!(e, EditError::Exists(_)), "{e}");
}

/// A raw edit brings the model's own project, not the app's: a pane must
/// still have its own session name (another's would share its holder), and
/// no agent (the server records that from hooks only).
#[test]
fn an_import_must_name_each_panes_own_session_and_no_agent() {
    let app: AppProject = serde_json::from_str(FIXTURE).unwrap();
    let fresh = || import(&app, &BTreeMap::new(), None).unwrap();
    let mut project = fresh();
    project.tabs[0].root.panes_mut()[0].session = "p-000000000000".into();
    let e = Workspace::default()
        .apply(Edit::ImportProject { project })
        .unwrap_err();
    assert!(matches!(e, EditError::Invalid(_)), "{e}");

    let mut project = fresh();
    project.tabs[0].root.panes_mut()[0].agent = Some(zetty_model::agents::AgentInfo {
        harness: zetty_model::agents::Harness::Claude,
        session: "s".into(),
        cwd: None,
        config: None,
    });
    let e = Workspace::default()
        .apply(Edit::ImportProject {
            project: project.clone(),
        })
        .unwrap_err();
    assert!(matches!(e, EditError::Invalid(_)), "{e}");
    // Nor in place of a switched project's layout.
    let mut ws = Workspace::default();
    ws.apply(Edit::ImportProject { project: fresh() }).unwrap();
    let e = ws.apply(Edit::ReplaceProject { project }).unwrap_err();
    assert!(matches!(e, EditError::Invalid(_)), "{e}");
}

/// An import starts every pane's session under the edit lock, one after
/// another: a project with more panes than any window holds is refused.
#[test]
fn an_import_of_too_many_panes_is_refused() {
    let app: AppProject = serde_json::from_str(FIXTURE).unwrap();
    let mut project = import(&app, &BTreeMap::new(), None).unwrap();
    let template = project.tabs[1].clone();
    let fill = zetty_model::MAX_PANES_PER_PROJECT - 4 + 1;
    for _ in 0..fill {
        let mut t = template.clone();
        t.id = zetty_model::Id::random();
        for pane in t.root.panes_mut() {
            pane.id = zetty_model::Id::random();
            pane.session = format!("p-{}", &pane.id.to_string()[..12]);
        }
        project.tabs.push(t);
    }
    let e = Workspace::default()
        .apply(Edit::ImportProject {
            project: project.clone(),
        })
        .unwrap_err();
    assert!(
        matches!(e, EditError::Invalid(ref why) if why.contains("panes")),
        "{e}"
    );
    // One fewer is fine.
    project.tabs.pop();
    Workspace::default()
        .apply(Edit::ImportProject { project })
        .unwrap();
}
