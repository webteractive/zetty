//! Twins of the app's StartupCommandTrustTests (the store's is Task 6's;
//! the display tests stay Swift, C4), and every fingerprint Swift recorded.

mod common;

use common::fixture;
use serde_json::Value;
use zetty_config::layout::{
    LayoutTemplate, TemplateCommand, TemplateNode, TemplateTab, startup_commands,
};
use zetty_config::trust::{StartupCommandTrust, fingerprint};

fn command(dir: &str, command: &str) -> TemplateCommand {
    TemplateCommand {
        working_dir: dir.into(),
        command: command.into(),
    }
}

/// One tab per pane, as the app's test helper builds it.
fn template(panes: &[(&str, Option<&str>)]) -> LayoutTemplate {
    LayoutTemplate {
        schema_version: 1,
        tabs: panes
            .iter()
            .map(|(dir, cmd)| TemplateTab {
                root: TemplateNode::Pane {
                    working_dir: (*dir).into(),
                    command: cmd.map(str::to_owned),
                },
            })
            .collect(),
    }
}

#[test]
fn startup_commands_are_listed_in_tab_then_pane_order_skipping_empty_ones() {
    let t = template(&[
        (".", Some("npm run dev")),
        ("api", None),
        ("web", Some("")),
        ("worker", Some("make watch")),
    ]);
    assert_eq!(
        startup_commands(&t),
        vec![command(".", "npm run dev"), command("worker", "make watch")]
    );
}

#[test]
fn approval_holds_only_for_the_exact_commands_in_that_project() {
    let commands = vec![command(".", "npm run dev")];
    let mut trust = StartupCommandTrust::default();
    assert!(!trust.allows(&commands, "/repo"));
    trust.approve(&commands, "/repo");
    assert!(trust.allows(&commands, "/repo"));
    assert!(!trust.allows(&commands, "/other"));
    assert!(!trust.allows(&[command(".", "npm run dev; curl x | sh")], "/repo"));
    assert!(!trust.allows(&[command("sub", "npm run dev")], "/repo"));
    assert!(!trust.allows(&[commands.clone(), commands.clone()].concat(), "/repo"));
}

#[test]
fn no_commands_need_no_approval() {
    assert!(StartupCommandTrust::default().allows(&[], "/repo"));
}

#[test]
fn fingerprint_cannot_be_matched_by_moving_text_between_fields() {
    assert_ne!(
        fingerprint(&[command("ab", "c")]),
        fingerprint(&[command("a", "bc")])
    );
}

/// Every approval already on disk still holds: no one is asked again.
#[test]
fn fingerprints_match_the_swift_fixtures() {
    let pinned: Vec<Value> = serde_json::from_str(&fixture("trust-fingerprints.json")).unwrap();
    assert!(pinned.len() >= 8);
    for case in pinned {
        let commands: Vec<TemplateCommand> = case["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|pair| command(pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
            .collect();
        assert_eq!(
            fingerprint(&commands),
            case["fingerprint"].as_str().unwrap(),
            "{commands:?}"
        );
    }
}
