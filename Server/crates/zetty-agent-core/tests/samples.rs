//! The bridge's JSON, one sample per variant in `samples/`
//! (`<kind>-<variant>.json`), read by these tests and by the app's Swift
//! tests: both sides agree on every message.

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use zetty_agent_core::bridge::{CoreReply, CoreRequest, HostReply, HostRequest};
use zetty_agent_core::seams::Event;

const CORE_REQUEST: &[&str] = &[
    "apply_report",
    "observe_foreground",
    "busy",
    "restart",
    "handoff",
    "cancel_handoff",
    "observe_hook",
    "targets",
    "sweep_briefs",
    "hibernate",
    "cancel_hibernate",
    "hibernation_state",
    "plan_wake",
    "plan_pane_wake",
    "consume_on_event",
    "auto_candidates",
    "should_hibernate",
    "note_input",
    "records",
    "delete_record",
    "unmark_wake",
    "prune",
    "note_finished",
    "box_empty",
    "read_rests",
    "teardown",
];

const CORE_REPLY: &[&str] = &[
    "done",
    "applied",
    "observed",
    "busy_panes",
    "started",
    "asked",
    "refused",
    "declined",
    "cancelled",
    "targets",
    "hibernating",
    "hibernation_state",
    "wake_lines",
    "pane_wake",
    "consumed",
    "candidates",
    "decision",
    "noted",
    "records",
    "finish_noted",
    "box",
    "rests",
    "teardown",
    "error",
];

const CORE_EVENT: &[&str] = &[
    "job_started",
    "job_finished",
    "agent_status",
    "hibernation_finished",
];

const HOST_REQUEST: &[&str] = &["process_table", "session_pid", "screen", "send", "kill"];

const HOST_REPLY: &[&str] = &["ps", "pid", "screen", "sent", "killed"];

const KINDS: &[(&str, &[&str])] = &[
    ("core-request", CORE_REQUEST),
    ("core-reply", CORE_REPLY),
    ("core-event", CORE_EVENT),
    ("host-request", HOST_REQUEST),
    ("host-reply", HOST_REPLY),
];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples")
}

fn sample(kind: &str, variant: &str) -> serde_json::Value {
    let path = dir().join(format!("{kind}-{variant}.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn every_variant_has_a_sample() {
    let mut want: Vec<String> = KINDS
        .iter()
        .flat_map(|(kind, variants)| variants.iter().map(move |v| format!("{kind}-{v}.json")))
        .collect();
    want.sort();
    let mut have: Vec<String> = std::fs::read_dir(dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".json"))
        .collect();
    have.sort();
    assert_eq!(have, want);
}

/// Read as `T`, written back, and the same JSON; its `type` is the variant.
fn round_trips<T: Serialize + DeserializeOwned>(kind: &str, variants: &[&str]) {
    for v in variants {
        let json = sample(kind, v);
        assert_eq!(json["type"], *v, "{kind}-{v}: its type");
        let typed: T =
            serde_json::from_value(json.clone()).unwrap_or_else(|e| panic!("{kind}-{v}: {e}"));
        assert_eq!(serde_json::to_value(&typed).unwrap(), json, "{kind}-{v}");
    }
}

#[test]
fn every_sample_round_trips() {
    round_trips::<CoreRequest>("core-request", CORE_REQUEST);
    round_trips::<CoreReply>("core-reply", CORE_REPLY);
    round_trips::<Event>("core-event", CORE_EVENT);
    round_trips::<HostRequest>("host-request", HOST_REQUEST);
    round_trips::<HostReply>("host-reply", HOST_REPLY);
}
