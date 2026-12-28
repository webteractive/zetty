//! One handoff record shape, written by both hosts; both old shapes load
//! (the app's `HandoffRecordTests`, and zettyd's records).

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;

use zetty_agent_core::lines::WakeChoice;
use zetty_agent_core::records::{APPLE_EPOCH, HandoffRecord, RecordStore};
use zetty_model::agents::Harness;

const SURFACE: &str = "045C5269-31AD-4EE6-9698-096263D638A5";

fn record() -> HandoffRecord {
    HandoffRecord {
        surface: SURFACE.into(),
        agent: Harness::Claude,
        session_id: "c3304ad1-f1bd".into(),
        cwd: Some("/Users/me/app".into()),
        account_id: Some("work".into()),
        config: None,
        requested_at: 1_000.0,
        project: None,
        title: None,
        wake: None,
    }
}

#[test]
fn a_record_round_trips() {
    let r = record();
    let json = serde_json::to_string(&r).unwrap();
    assert_eq!(serde_json::from_str::<HandoffRecord>(&json).unwrap(), r);
    let mut full = record();
    full.config = Some("/Users/me/.claude-work".into());
    full.project = Some("/Users/me/app".into());
    full.title = Some("Fix the importer".into());
    full.wake = Some(WakeChoice::Fresh);
    let json = serde_json::to_string(&full).unwrap();
    assert_eq!(serde_json::from_str::<HandoffRecord>(&json).unwrap(), full);
}

// The app's keys, its 2001 epoch, nothing absent written: an app that has
// not moved to the core reads what the core writes.
#[test]
fn the_record_is_written_with_the_apps_keys() {
    let v: serde_json::Value = serde_json::to_value(record()).unwrap();
    assert_eq!(
        v,
        serde_json::json!({
            "surface": SURFACE, "agent": "claude", "sessionID": "c3304ad1-f1bd",
            "cwd": "/Users/me/app", "accountID": "work", "requestedAt": 1_000.0 - APPLE_EPOCH,
        })
    );
}

#[test]
fn both_old_record_shapes_load() {
    let app = format!(
        r#"{{"surface":"{SURFACE}","agent":"claude","sessionID":"s","cwd":"/p","accountID":"@default","requestedAt":{},"project":"/Users/me/app","title":"T","wake":"resume"}}"#,
        1_000.0 - APPLE_EPOCH
    );
    let a: HandoffRecord = serde_json::from_str(&app).unwrap();
    assert_eq!(a.requested_at, 1_000.0);
    assert_eq!(a.surface, SURFACE);
    assert_eq!(a.wake, Some(WakeChoice::Resume));
    assert_eq!(a.project.as_deref(), Some("/Users/me/app"));

    let server = r#"{"pane":"0123456789abcdef0123456789abcdef","project":"fedcba9876543210fedcba9876543210",
        "agent":{"harness":"codex","session":"s2","cwd":"/tmp","config":""},"title":"T2","requested_at":1000.0}"#;
    let z: HandoffRecord = serde_json::from_str(server).unwrap();
    assert_eq!(z.requested_at, 1_000.0);
    assert_eq!(z.surface, "0123456789abcdef0123456789abcdef");
    assert_eq!(z.agent, Harness::Codex);
    assert_eq!(z.session_id, "s2");
    assert_eq!(z.cwd.as_deref(), Some("/tmp"));
    assert_eq!(z.config, None, "\"\" is the default login");
    assert_eq!(
        z.project.as_deref(),
        Some("fedcba9876543210fedcba9876543210")
    );
    assert_eq!(z.title.as_deref(), Some("T2"));
}

#[test]
fn files_are_named_after_the_surface() {
    let dir = tempfile::tempdir().unwrap();
    let store = RecordStore {
        dir: dir.path().join("handoffs"),
    };
    store.save(&record()).unwrap();
    assert!(
        dir.path()
            .join(format!("handoffs/{SURFACE}.json"))
            .is_file()
    );
    assert_eq!(store.load(SURFACE), Some(record()));
    assert_eq!(store.load("notes"), None);
    assert_eq!(store.all(), vec![record()]);
    store.remove(SURFACE);
    assert!(store.all().is_empty());
}

#[test]
fn a_saved_record_is_private() {
    let dir = tempfile::tempdir().unwrap();
    let store = RecordStore {
        dir: dir.path().join("handoffs"),
    };
    store.save(&record()).unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&store.dir), 0o700);
    assert_eq!(mode(&store.dir.join(format!("{SURFACE}.json"))), 0o600);
}

#[test]
fn a_sweep_keeps_what_it_is_told_to() {
    let dir = tempfile::tempdir().unwrap();
    let store = RecordStore {
        dir: dir.path().to_path_buf(),
    };
    let mut other = record();
    other.surface = "OTHER".into();
    store.save(&record()).unwrap();
    store.save(&other).unwrap();
    store.sweep(&|r| r.surface == SURFACE);
    assert_eq!(store.all(), vec![record()]);
}

// A project wakes as one pane and the other handoffs wait for a new tab or
// split, so the pane a handoff came from is gone while it waits.
#[test]
fn a_handoff_waits_in_its_project_until_it_is_picked() {
    let mut r = record();
    r.project = Some("/Users/me/app".into());
    r.title = Some("Fix the importer".into());
    let none = BTreeSet::new();
    assert!(
        r.is_waiting("/Users/me/app", &none),
        "its pane need not exist any more"
    );
    assert!(!r.is_waiting("/Users/me/site", &BTreeSet::from([SURFACE.to_owned()])));
    assert_eq!(r.label(), "Claude · Fix the importer");
    r.wake = Some(WakeChoice::Resume);
    assert!(!r.is_waiting("/Users/me/app", &none));
}

#[test]
fn the_project_a_handoff_names_survives_being_written_and_read_back() {
    let mut r = record();
    r.project = Some("/Users/me/app".into());
    let back: HandoffRecord = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert!(back.is_waiting("/Users/me/app", &BTreeSet::new()));
}

#[test]
fn an_older_record_belongs_to_the_pane_it_came_from() {
    let mut old = record();
    old.agent = Harness::Codex;
    assert!(old.is_waiting("/any", &BTreeSet::from([SURFACE.to_owned()])));
    assert!(!old.is_waiting("/any", &BTreeSet::new()));
    assert_eq!(old.label(), "Codex");
}

#[test]
fn a_label_drops_what_the_harness_drew_in_front_of_the_title() {
    let label = |t: Option<&str>| {
        let mut r = record();
        r.title = t.map(str::to_owned);
        r.label()
    };
    assert_eq!(
        label(Some("✳ Release notes in notes.md")),
        "Claude · Release notes in notes.md"
    );
    assert_eq!(
        label(Some("⠋  Importer.swift retry logic")),
        "Claude · Importer.swift retry logic"
    );
    assert_eq!(
        label(Some("Flaky SyncTests.swift test")),
        "Claude · Flaky SyncTests.swift test"
    );
    assert_eq!(label(Some("✳ ")), "Claude");
    assert_eq!(label(None), "Claude");
}
