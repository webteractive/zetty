//! Waking a hibernated project: the whole layout, each pane back from its
//! own handoff, or one pane started as picked (the app's `HandoffWake`,
//! `queueHandoffWake`, `wakeProject(_:startingWith:)`, `consumeHandoff`).

use std::collections::BTreeSet;

use zetty_agent_core::foreground::PaneForeground;
use zetty_agent_core::lines::{ResumeLogin, WakeChoice};
use zetty_agent_core::records::{HandoffRecord, RecordStore};
use zetty_agent_core::seams::Clock;
use zetty_agent_core::testing::{FakeClock, ScriptedPane};
use zetty_agent_core::wake::{
    CONSUME_BACKSTOP, OnePaneWake, PaneStart, RESUME_GRACE, RecordAfter, SHELL_WITHIN, WakeLine,
    WakeTyping, apply_wake, consumes_at_backstop, consumes_on_event, plan_one_pane, plan_pane,
    record_after, type_wake_line, waiting_handoffs,
};
use zetty_model::agents::Harness;

const NOW: f64 = 2_000_000_000.0;

fn record(surface: &str, at: f64) -> HandoffRecord {
    HandoffRecord {
        surface: surface.into(),
        agent: Harness::Claude,
        session_id: "a1b2c3d4-0001".into(),
        cwd: Some("/w".into()),
        account_id: None,
        config: None,
        requested_at: at,
        project: Some("P".into()),
        title: Some("✳ Fix it".into()),
        wake: None,
    }
}

fn login() -> ResumeLogin {
    ResumeLogin::default()
}

fn agent_line(w: &WakeLine) -> (&str, bool) {
    match w {
        WakeLine::Agent { line, resuming } => (line.as_str(), *resuming),
        WakeLine::Shell => panic!("a shell"),
    }
}

// The whole layout.

#[test]
fn a_pane_without_a_record_wakes_as_a_shell() {
    assert_eq!(plan_pane(None, None, &login(), true), WakeLine::Shell);
}

#[test]
fn a_record_wakes_by_resuming_with_the_wake_message() {
    let r = record("A", NOW);
    let w = plan_pane(Some(&r), None, &login(), true);
    let (line, resuming) = agent_line(&w);
    assert!(resuming);
    assert!(
        line.starts_with("cd '/w' && claude --resume 'a1b2c3d4-0001' 'This project was hibernated"),
        "{line}"
    );
}

#[test]
fn a_gone_conversation_wakes_as_a_new_one() {
    let r = record("A", NOW);
    let w = plan_pane(Some(&r), None, &login(), false);
    assert_eq!(agent_line(&w), ("cd '/w' && claude", false));
}

#[test]
fn the_choice_picked_wins_over_the_one_remembered() {
    let mut r = record("A", NOW);
    r.wake = Some(WakeChoice::Fresh);
    assert_eq!(
        agent_line(&plan_pane(Some(&r), None, &login(), true)),
        ("cd '/w' && claude", false)
    );
    assert_eq!(
        plan_pane(Some(&r), Some(WakeChoice::Shell), &login(), true),
        WakeLine::Shell
    );
}

#[test]
fn a_harness_that_cannot_resume_wakes_as_a_shell() {
    let mut r = record("A", NOW);
    r.agent = Harness::Other("aider".into());
    assert_eq!(plan_pane(Some(&r), None, &login(), true), WakeLine::Shell);
}

#[test]
fn a_login_is_typed_in_front_of_the_harness() {
    let r = record("A", NOW);
    let mut l = login();
    l.environment.insert(
        "CLAUDE_CONFIG_DIR".into(),
        "/Users/me/.zetty/accounts/w".into(),
    );
    let w = plan_pane(Some(&r), Some(WakeChoice::Fresh), &l, true);
    assert_eq!(
        agent_line(&w).0,
        "cd '/w' && CLAUDE_CONFIG_DIR='/Users/me/.zetty/accounts/w' claude"
    );
}

// A wake line typed later remembers how it was picked; a shell wake spends
// the record.
#[test]
fn a_wake_on_its_way_back_remembers_its_choice() {
    let dir = tempfile::tempdir().unwrap();
    let store = RecordStore {
        dir: dir.path().into(),
    };
    let r = record("A", NOW);
    store.save(&r).unwrap();
    let line = plan_pane(Some(&r), Some(WakeChoice::Fresh), &login(), true);
    apply_wake(&store, &r, WakeChoice::Fresh, &line);
    assert_eq!(store.load("A").unwrap().wake, Some(WakeChoice::Fresh));
}

#[test]
fn a_shell_wake_removes_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let store = RecordStore {
        dir: dir.path().into(),
    };
    let r = record("A", NOW);
    store.save(&r).unwrap();
    apply_wake(&store, &r, WakeChoice::Shell, &WakeLine::Shell);
    assert!(store.load("A").is_none());
}

// Waiting handoffs.

#[test]
fn waiting_handoffs_are_this_projects_unpicked_ones_newest_first() {
    let mut other = record("O", NOW + 5.0);
    other.project = Some("Q".into());
    let mut picked = record("W", NOW + 9.0);
    picked.wake = Some(WakeChoice::Resume);
    let mut old = record("L", NOW + 7.0);
    old.project = None;
    let records = vec![
        record("A", NOW),
        record("B", NOW + 1.0),
        other,
        picked,
        old.clone(),
    ];
    let panes = BTreeSet::from(["l".to_owned()]);
    let got: Vec<_> = waiting_handoffs(&records, "P", &panes)
        .into_iter()
        .map(|r| r.surface)
        .collect();
    // An older record without a project is its pane's, matched without case.
    assert_eq!(got, vec!["L", "B", "A"]);
}

#[test]
fn a_label_names_the_agent_and_the_title_without_its_lead_in() {
    assert_eq!(record("A", NOW).label(), "Claude · Fix it");
    let mut r = record("A", NOW);
    r.title = Some("⠂ ".into());
    assert_eq!(r.label(), "Claude");
}

// One pane.

#[test]
fn one_pane_wake_resumes_the_picked_handoff_and_spends_it() {
    let picked = record("A", NOW);
    let w = plan_one_pane(
        &["A".into(), "B".into()],
        std::slice::from_ref(&picked),
        &PaneStart::Handoff("A".into()),
        "A",
        &login(),
        true,
    );
    assert_eq!(w.keep_pane, "A");
    assert!(agent_line(&w.line).1);
    assert_eq!(w.remove_record.as_deref(), Some("A"));
    assert!(w.rekey.is_empty());
}

#[test]
fn one_pane_wake_rekeys_the_other_waiting_records() {
    // The kept pane is B, which holds a handoff of its own that was not
    // picked: it would be overwritten the next time B hands off.
    let waiting = vec![record("A", NOW), record("B", NOW + 1.0)];
    let w = plan_one_pane(
        &["B".into()],
        &waiting,
        &PaneStart::Handoff("A".into()),
        "B",
        &login(),
        true,
    );
    assert_eq!(w.rekey.len(), 1);
    let (old, new) = &w.rekey[0];
    assert_eq!(old, "B");
    assert_ne!(new, "B");
    // A new id in the same form as the old: the app's UUID or zettyd's hex.
    let app = plan_one_pane(
        &[],
        &[record("0E4F2B6C-1111-4A2B-9C3D-5E6F7A8B9C0D", NOW)],
        &PaneStart::Shell,
        "0E4F2B6C-1111-4A2B-9C3D-5E6F7A8B9C0D",
        &login(),
        true,
    );
    let fresh = &app.rekey[0].1;
    assert_eq!(fresh.len(), 36);
    assert_eq!(fresh, &fresh.to_uppercase());
    let hex = plan_one_pane(
        &[],
        &[record("0123456789abcdef0123456789abcdef", NOW)],
        &PaneStart::Shell,
        "0123456789abcdef0123456789abcdef",
        &login(),
        true,
    );
    let fresh = &hex.rekey[0].1;
    assert_eq!(fresh.len(), 32);
    assert!(
        fresh
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
}

#[test]
fn one_pane_wake_starts_a_fresh_agent_or_a_shell() {
    let w: OnePaneWake = plan_one_pane(
        &[],
        &[],
        &PaneStart::Fresh(Harness::Codex),
        "A",
        &login(),
        true,
    );
    assert_eq!(agent_line(&w.line), ("codex", false));
    assert_eq!(w.remove_record, None);
    let s = plan_one_pane(&[], &[], &PaneStart::Shell, "A", &login(), true);
    assert_eq!(s.line, WakeLine::Shell);
    assert_eq!(s.remove_record, None);
}

#[test]
fn one_pane_wake_of_a_gone_conversation_starts_a_new_one() {
    let w = plan_one_pane(
        &[],
        &[record("A", NOW)],
        &PaneStart::Handoff("A".into()),
        "A",
        &login(),
        false,
    );
    assert_eq!(agent_line(&w.line), ("cd '/w' && claude", false));
    assert_eq!(w.remove_record.as_deref(), Some("A"));
}

// Consuming the record.

#[test]
fn a_record_is_consumed_by_a_live_hook_event_of_a_waking_pane() {
    assert!(consumes_on_event(true, false));
    assert!(
        !consumes_on_event(true, true),
        "the startup replay is old news"
    );
    assert!(!consumes_on_event(false, false));
}

#[test]
fn the_backstop_consumes_once_the_agent_is_seen_in_front() {
    assert_eq!(CONSUME_BACKSTOP, 60.0);
    let claude = PaneForeground::Tool {
        name: "claude".into(),
        pid: 9,
    };
    assert!(consumes_at_backstop(&claude, &Harness::Claude));
    assert!(!consumes_at_backstop(&claude, &Harness::Codex));
    assert!(!consumes_at_backstop(
        &PaneForeground::Shell,
        &Harness::Claude
    ));
    assert!(!consumes_at_backstop(
        &PaneForeground::Unknown,
        &Harness::Claude
    ));
}

// Typing the line.

#[test]
fn the_line_is_ctrl_e_ctrl_u_then_the_line() {
    let pane = ScriptedPane::new(vec!["$ "]);
    let clock = FakeClock::at(NOW);
    assert_eq!(type_wake_line(&pane, &clock, "claude"), WakeTyping::Typed);
    assert_eq!(pane.sent(), vec![b"\x05\x15claude\r".to_vec()]);
    assert!(
        clock.now() - NOW <= RESUME_GRACE,
        "waited no longer than the grace"
    );
}

#[test]
fn the_line_is_not_typed_over_a_running_agent() {
    let pane = ScriptedPane::new(vec!["❯ "]);
    pane.set_foreground(PaneForeground::Tool {
        name: "claude".into(),
        pid: 9,
    });
    assert_eq!(
        type_wake_line(&pane, &FakeClock::at(NOW), "claude --resume x"),
        WakeTyping::AgentBack
    );
    assert!(pane.sent().is_empty());
}

// Only a shell takes the line: a program in front (an editor, a pager) or a
// front that cannot be read gets nothing, once the wait for the shell ends.
#[test]
fn the_line_is_typed_only_into_a_shell() {
    for front in [
        PaneForeground::Tool {
            name: "vim".into(),
            pid: 9,
        },
        PaneForeground::Unknown,
    ] {
        let pane = ScriptedPane::new(vec!["~"]);
        pane.set_foreground(front.clone());
        let clock = FakeClock::at(NOW);
        assert_eq!(
            type_wake_line(&pane, &clock, "claude --resume x"),
            WakeTyping::NoShell,
            "{front:?}"
        );
        assert!(pane.sent().is_empty(), "{front:?}");
        assert!(
            clock.now() - NOW >= SHELL_WITHIN,
            "gave up early: {front:?}"
        );
    }
}

#[test]
fn a_shell_that_settles_early_is_typed_into_before_the_grace_ends() {
    let pane = ScriptedPane::new(vec!["", "Last login", "$ ", "$ "]);
    let clock = FakeClock::at(NOW);
    assert_eq!(type_wake_line(&pane, &clock, "claude"), WakeTyping::Typed);
    assert!(clock.now() - NOW < RESUME_GRACE);
}

// A record on its way back is never left marked to be typed at some later
// start (final review, Important 3): an agent already back has come back,
// so its record is spent; a shell that never came un-marks it, so it waits
// to be picked again instead of landing in a shell somebody is using.
#[test]
fn a_line_not_typed_never_leaves_its_record_marked() {
    assert_eq!(record_after(WakeTyping::Typed), RecordAfter::Watch);
    assert_eq!(record_after(WakeTyping::AgentBack), RecordAfter::Spend);
    assert_eq!(record_after(WakeTyping::NoShell), RecordAfter::Unmark);
}
