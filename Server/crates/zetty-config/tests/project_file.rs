//! Twins of the app's ProjectFileTests and ProjectFileLimitsTests: the
//! repo's `.zetty/project.json` is someone else's file.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use zetty_config::files::{
    LayoutTemplateStore, PROJECT_FILE_MAX, ProjectFile, load_project_file, save_project_file,
};
use zetty_config::layout::{LayoutTemplate, TemplateNode, TemplateTab};

fn repo() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join(".zetty")).unwrap();
    root
}

fn project_json(root: &Path) -> std::path::PathBuf {
    root.join(".zetty/project.json")
}

fn one_pane(command: Option<&str>) -> LayoutTemplate {
    LayoutTemplate {
        schema_version: 1,
        tabs: vec![TemplateTab {
            root: TemplateNode::Pane {
                working_dir: ".".into(),
                command: command.map(str::to_owned),
            },
        }],
    }
}

#[test]
fn an_oversized_project_file_is_ignored() {
    let root = repo();
    let padding = " ".repeat(PROJECT_FILE_MAX as usize);
    fs::write(
        project_json(root.path()),
        format!("{{{padding}\"schemaVersion\": 1}}"),
    )
    .unwrap();
    assert_eq!(load_project_file(root.path()), None);
}

#[test]
fn a_project_file_that_is_a_device_is_ignored() {
    let root = repo();
    symlink("/dev/zero", project_json(root.path())).unwrap();
    assert_eq!(load_project_file(root.path()), None);
}

#[test]
fn a_project_file_linked_to_a_regular_file_still_loads() {
    let root = repo();
    let real = root.path().join("shared.json");
    fs::write(&real, r#"{"schemaVersion": 1, "startupCommand": "make"}"#).unwrap();
    symlink(&real, project_json(root.path())).unwrap();
    assert_eq!(
        load_project_file(root.path())
            .unwrap()
            .startup_command
            .as_deref(),
        Some("make")
    );
}

#[test]
fn project_file_round_trips_through_repo_file() {
    let root = tempfile::tempdir().unwrap();
    let file = ProjectFile {
        schema_version: 1,
        layout_template: Some(one_pane(Some("make dev"))),
        startup_command: Some("make dev".into()),
        env_names: Some(vec!["API_KEY".into(), "DB_URL".into()]),
    };
    save_project_file(root.path(), &file).unwrap();
    assert!(project_json(root.path()).exists());
    assert_eq!(load_project_file(root.path()), Some(file));
}

#[test]
fn project_file_load_tolerates_missing_and_corrupt() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(load_project_file(root.path()), None);
    fs::create_dir_all(root.path().join(".zetty")).unwrap();
    fs::write(project_json(root.path()), "not json").unwrap();
    assert_eq!(load_project_file(root.path()), None);
}

#[test]
fn project_file_ignores_hand_edited_env_values() {
    let root = repo();
    let json = r#"{"schemaVersion":1,"envNames":["API_KEY"],"env":{"API_KEY":"secret"}}"#;
    fs::write(project_json(root.path()), json).unwrap();
    let loaded = load_project_file(root.path()).unwrap();
    assert_eq!(loaded.env_names, Some(vec!["API_KEY".to_owned()]));
    save_project_file(root.path(), &loaded).unwrap();
    assert!(
        !fs::read_to_string(project_json(root.path()))
            .unwrap()
            .contains("secret")
    );
}

#[test]
fn layout_template_store_round_trips_and_tolerates_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let store = LayoutTemplateStore {
        dir: dir.path().into(),
    };
    assert_eq!(store.load(), None);
    let template = one_pane(None);
    store.save(&template).unwrap();
    assert_eq!(store.load(), Some(template));
    fs::write(dir.path().join("layout-template.json"), "broken").unwrap();
    assert_eq!(store.load(), None);
}

/// A new repo file gets the umask like any other, never 0666 outright.
#[test]
fn a_new_project_file_is_not_writable_by_everyone() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    save_project_file(root.path(), &ProjectFile::default()).unwrap();
    let mode = fs::metadata(project_json(root.path()))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o002, 0, "{mode:o}");
}
