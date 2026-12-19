//! `Edit::ImportProject` refuses what would break the workspace.

use std::collections::BTreeMap;

use serde_json::Value;
use zetty_model::app_format::{AppProject, import};
use zetty_model::{Edit, EditError, Node, RATIO_MIN, Workspace};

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
    let e = with(|v| split(v)["ratio"] = serde_json::json!(1e39)).unwrap_err();
    assert!(matches!(e, EditError::Invalid(_)), "{e}");
}

#[test]
fn a_ratio_out_of_range_is_clamped_and_saves() {
    let ws = with(|v| split(v)["ratio"] = serde_json::json!(-3)).unwrap();
    let Node::Split { ratio, .. } = &ws.projects[0].tabs[0].root else {
        panic!()
    };
    assert_eq!(*ratio, RATIO_MIN);
    let saved = serde_json::to_string(&ws).unwrap();
    assert!(serde_json::from_str::<Workspace>(&saved).is_ok());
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
