//! The app's other files: project settings and their canonical keys, the
//! trust store, and the bytes each store writes.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use common::fixture;
use serde_json::Value;
use zetty_config::files::{
    LayoutTemplateStore, ProjectFile, ProjectSettingsStore, TrustStore, canonical_key,
    save_project_file,
};
use zetty_config::layout::{LayoutTemplate, TemplateCommand};
use zetty_config::project::{ProjectSettings, ProjectSettingsFile};
use zetty_config::trust::StartupCommandTrust;

#[test]
fn store_round_trips_and_tolerates_missing_or_corrupt_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = ProjectSettingsStore {
        dir: dir.path().into(),
    };
    assert_eq!(store.load(), ProjectSettingsFile::default());
    let mut file = ProjectSettingsFile::default();
    file.set(
        "/work/api",
        ProjectSettings {
            name: Some("API".into()),
            color: Some("sky".into()),
            ..Default::default()
        },
    );
    store.save(&file).unwrap();
    assert_eq!(store.load(), file);
    fs::write(dir.path().join("project-settings.json"), "not json").unwrap();
    assert_eq!(store.load(), ProjectSettingsFile::default());
}

#[test]
fn canonical_key_normalizes_paths() {
    let home = Path::new("/Users/me");
    assert_eq!(canonical_key("~/AI/zetty", home), "/Users/me/AI/zetty");
    assert_eq!(canonical_key("~", home), "/Users/me");
    assert_eq!(canonical_key("/a/b/../c", home), "/a/c");
    assert_eq!(
        canonical_key("/nonexistent-zetty-x/", home),
        "/nonexistent-zetty-x"
    );
    assert_eq!(canonical_key("@home", home), "@home");
}

#[test]
fn canonical_key_strips_private_like_foundation() {
    let home = Path::new("/Users/me");
    if cfg!(target_os = "macos") {
        assert_eq!(canonical_key("/tmp", home), "/tmp");
        assert_eq!(canonical_key("/private/tmp", home), "/tmp");
        assert_eq!(
            canonical_key("/private/tmp/zetty-no-such/x", home),
            "/tmp/zetty-no-such/x"
        );
        assert_eq!(canonical_key("/private/tmp/../tmp", home), "/tmp");
    }
    // A /private the root does not answer to is left alone.
    assert_eq!(
        canonical_key("/private/zetty-no-such-top/x", home),
        "/private/zetty-no-such-top/x"
    );
}

#[test]
fn canonical_keys_match_the_swift_fixture() {
    let pinned: Value = serde_json::from_str(&fixture("canonical-keys.json")).unwrap();
    let made = tempfile::tempdir().unwrap();
    fs::create_dir_all(made.path().join("real/sub")).unwrap();
    symlink(made.path().join("real"), made.path().join("link")).unwrap();
    let tmp = made.path().to_str().unwrap().to_owned();
    let private_tmp = if tmp.starts_with("/var/") {
        format!("/private{tmp}")
    } else {
        tmp.clone()
    };
    let home = std::env::var("HOME").unwrap();
    let placed = |s: &str| {
        s.replace("<private-tmp>", &private_tmp)
            .replace("<tmp>", &tmp)
            .replace("<home>", &home)
    };
    let cases = pinned["cases"].as_array().unwrap();
    assert!(cases.len() >= 15);
    for case in cases {
        let input = case["input"].as_str().unwrap();
        let key = canonical_key(&placed(input), Path::new(&home));
        assert_eq!(key, placed(case["key"].as_str().unwrap()), "{input}");
    }
}

#[test]
fn trust_store_round_trips_and_starts_empty_when_missing_or_broken() {
    let dir = tempfile::tempdir().unwrap();
    let store = TrustStore {
        dir: dir.path().join("support"),
    };
    assert_eq!(store.load(), StartupCommandTrust::default());
    let mut trust = StartupCommandTrust::default();
    trust.approve(
        &[TemplateCommand {
            working_dir: ".".into(),
            command: "make".into(),
        }],
        "/repo",
    );
    store.save(&trust).unwrap();
    assert_eq!(store.load(), trust);
    fs::write(
        dir.path().join("support/startup-command-trust.json"),
        "not json",
    )
    .unwrap();
    assert_eq!(store.load(), StartupCommandTrust::default());
}

/// Each store writes what the app's JSON encoder wrote for the same value.
#[test]
fn files_are_written_as_swift_wrote_them() {
    let dir = tempfile::tempdir().unwrap();
    let read = |name: &str| fs::read_to_string(dir.path().join(name)).unwrap();
    for name in ["project-settings", "empty-settings"] {
        let file: ProjectSettingsFile =
            serde_json::from_str(&fixture(&format!("json/{name}.input.json"))).unwrap();
        ProjectSettingsStore {
            dir: dir.path().into(),
        }
        .save(&file)
        .unwrap();
        assert_eq!(
            read("project-settings.json"),
            fixture(&format!("json/{name}.json")),
            "{name}"
        );
    }
    let template: LayoutTemplate =
        serde_json::from_str(&fixture("json/layout-template.input.json")).unwrap();
    LayoutTemplateStore {
        dir: dir.path().into(),
    }
    .save(&template)
    .unwrap();
    assert_eq!(
        read("layout-template.json"),
        fixture("json/layout-template.json")
    );
    let trust: StartupCommandTrust =
        serde_json::from_str(&fixture("json/trust.input.json")).unwrap();
    TrustStore {
        dir: dir.path().into(),
    }
    .save(&trust)
    .unwrap();
    assert_eq!(
        read("startup-command-trust.json"),
        fixture("json/trust.json")
    );
    let project: ProjectFile =
        serde_json::from_str(&fixture("json/project-file.input.json")).unwrap();
    save_project_file(dir.path(), &project).unwrap();
    assert_eq!(
        read(".zetty/project.json"),
        fixture("json/project-file.json")
    );
}
