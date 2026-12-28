//! `hibernate-after`: which panes keep a project awake, the pass that picks
//! projects to put away, and typing as a change of mind (the app's
//! `HibernationEligibility`, `HibernationPolicy`, `evaluateAutoHibernation`
//! and `noteUserInput`).

use std::time::Duration;

use zetty_agent_core::auto_hibernate::{
    AutoPass, PASS_EVERY, PASS_STALE, PaneRest, ProjectUse, idle_for, keeps_awake,
    needs_prompt_box, note_input, should_hibernate,
};
use zetty_agent_core::busy::hands_off_quietly;
use zetty_agent_core::foreground::PaneForeground;
use zetty_agent_core::transcripts::modification_date;
use zetty_model::agents::{AgentInfo, AgentState, Harness};

fn front(f: Option<&str>) -> PaneForeground {
    match f {
        None => PaneForeground::Unknown,
        Some("") => PaneForeground::Shell,
        Some(name) => PaneForeground::Tool {
            name: name.into(),
            pid: 7,
        },
    }
}

fn pane(
    f: Option<&str>,
    status: Option<AgentState>,
    box_empty: Option<bool>,
    work: bool,
) -> PaneRest {
    PaneRest {
        front: front(f),
        status,
        background_work: work,
        prompt_box_empty: box_empty,
        transcript_at: None,
    }
}

use AgentState::{Idle, NeedsAttention, Running};

#[test]
fn an_idle_shell_never_keeps_a_project_awake() {
    assert!(!keeps_awake(&pane(Some(""), None, None, false)));
}

// B2: what could not be read is not idle.
#[test]
fn an_unreadable_pane_keeps_its_project_awake() {
    assert!(keeps_awake(&pane(None, None, None, false)));
    assert!(keeps_awake(&pane(None, Some(Idle), Some(true), false)));
}

#[test]
fn an_idle_agent_at_an_empty_box_may_be_put_away() {
    assert!(!keeps_awake(&pane(
        Some("claude"),
        Some(Idle),
        Some(true),
        false
    )));
    assert!(!keeps_awake(&pane(
        Some("codex"),
        Some(Idle),
        Some(true),
        false
    )));
}

#[test]
fn a_working_agent_keeps_it_awake() {
    assert!(keeps_awake(&pane(
        Some("claude"),
        Some(Running),
        Some(true),
        false
    )));
    assert!(keeps_awake(&pane(None, Some(Running), None, false)));
    assert!(keeps_awake(&pane(Some(""), Some(Running), None, false)));
}

#[test]
fn an_agent_waiting_on_a_question_keeps_it_awake() {
    assert!(keeps_awake(&pane(
        Some("claude"),
        Some(NeedsAttention),
        Some(false),
        false
    )));
    assert!(keeps_awake(&pane(
        Some("claude"),
        Some(NeedsAttention),
        None,
        false
    )));
    assert!(keeps_awake(&pane(
        Some(""),
        Some(NeedsAttention),
        None,
        false
    )));
}

#[test]
fn claudes_idle_notification_is_not_a_question() {
    assert!(!keeps_awake(&pane(
        Some("claude"),
        Some(NeedsAttention),
        Some(true),
        false
    )));
    assert!(needs_prompt_box(&pane(
        Some("claude"),
        Some(NeedsAttention),
        None,
        false
    )));
}

#[test]
fn a_draft_or_an_unread_box_keeps_it_awake() {
    assert!(keeps_awake(&pane(
        Some("claude"),
        Some(Idle),
        Some(false),
        false
    )));
    assert!(keeps_awake(&pane(Some("claude"), Some(Idle), None, false)));
}

#[test]
fn an_agent_whose_status_is_unknown_keeps_it_awake() {
    assert!(keeps_awake(&pane(Some("claude"), None, Some(true), false)));
}

#[test]
fn a_non_agent_foreground_command_keeps_it_awake() {
    assert!(keeps_awake(&pane(Some("nvim"), None, None, false)));
    assert!(keeps_awake(&pane(Some("npm"), None, None, false)));
}

#[test]
fn a_harness_with_no_handoff_grammar_keeps_it_awake_as_before() {
    assert!(keeps_awake(&pane(
        Some("aider"),
        Some(Idle),
        Some(true),
        false
    )));
}

#[test]
fn only_an_idle_handoff_agent_needs_its_box_read() {
    assert!(needs_prompt_box(&pane(
        Some("claude"),
        Some(Idle),
        None,
        false
    )));
    assert!(!needs_prompt_box(&pane(
        Some("claude"),
        Some(Running),
        None,
        false
    )));
    assert!(!needs_prompt_box(&pane(Some("nvim"), None, None, false)));
    assert!(!needs_prompt_box(&pane(Some(""), None, None, false)));
    assert!(!needs_prompt_box(&pane(None, Some(Idle), None, false)));
}

#[test]
fn the_idle_clock_runs_from_the_latest_signal() {
    assert_eq!(idle_for(Some(4_000.0), &[9_000.0], 10_000.0), 1_000.0);
    assert_eq!(idle_for(Some(4_000.0), &[], 10_000.0), 6_000.0);
    assert_eq!(idle_for(None, &[], 10_000.0), 0.0);
    assert_eq!(
        idle_for(Some(12_000.0), &[], 10_000.0),
        0.0,
        "never negative"
    );
}

#[test]
fn an_idle_agent_with_work_still_running_keeps_it_awake() {
    assert!(keeps_awake(&pane(
        Some("claude"),
        Some(Idle),
        Some(true),
        true
    )));
    assert!(keeps_awake(&pane(
        Some("claude"),
        Some(NeedsAttention),
        Some(true),
        true
    )));
    assert!(!needs_prompt_box(&pane(
        Some("claude"),
        Some(Idle),
        None,
        true
    )));
}

#[test]
fn a_requested_hibernate_ends_an_idle_claude_without_asking() {
    assert!(hands_off_quietly(&front(Some("claude")), Some(Idle), false));
    assert!(hands_off_quietly(
        &front(Some("claude")),
        Some(NeedsAttention),
        false
    ));
}

#[test]
fn a_requested_hibernate_still_asks_about_anything_else() {
    assert!(!hands_off_quietly(
        &front(Some("claude")),
        Some(Running),
        false
    ));
    assert!(!hands_off_quietly(&front(Some("claude")), None, false));
    assert!(!hands_off_quietly(&front(Some("claude")), Some(Idle), true));
    assert!(!hands_off_quietly(&front(Some("codex")), Some(Idle), false));
    assert!(!hands_off_quietly(&front(Some("sleep")), Some(Idle), false));
    assert!(!hands_off_quietly(&front(None), Some(Idle), false));
}

// The policy.

fn project(idle: f64) -> ProjectUse {
    ProjectUse {
        id: "P".into(),
        is_home: false,
        active: false,
        hibernated: false,
        auto_disabled: false,
        kept_awake: false,
        on_screen: false,
        last_used_at: Some(NOW - idle),
        preparing: false,
    }
}

const NOW: f64 = 1_000_000.0;
const AFTER: f64 = 600.0;

fn decide(p: ProjectUse) -> bool {
    should_hibernate(&p, &[], AFTER, NOW)
}

#[test]
fn hibernates_when_idle_and_quiet() {
    assert!(decide(project(700.0)));
}

#[test]
fn not_before_the_idle_threshold() {
    assert!(!decide(project(300.0)));
}

#[test]
fn never_when_disabled() {
    assert!(!should_hibernate(&project(9_999.0), &[], 0.0, NOW));
}

#[test]
fn never_when_active_on_screen_or_already_hibernated() {
    assert!(!decide(ProjectUse {
        active: true,
        ..project(9_999.0)
    }));
    assert!(!decide(ProjectUse {
        on_screen: true,
        ..project(9_999.0)
    }));
    assert!(!decide(ProjectUse {
        hibernated: true,
        ..project(9_999.0)
    }));
    assert!(!decide(ProjectUse {
        preparing: true,
        ..project(9_999.0)
    }));
}

#[test]
fn never_when_busy() {
    let busy = [pane(Some("nvim"), None, None, false)];
    assert!(!should_hibernate(&project(9_999.0), &busy, AFTER, NOW));
    let resting = [pane(Some("claude"), Some(Idle), Some(true), false)];
    assert!(should_hibernate(&project(9_999.0), &resting, AFTER, NOW));
}

#[test]
fn never_when_opted_out() {
    assert!(!decide(ProjectUse {
        auto_disabled: true,
        ..project(9_999.0)
    }));
}

#[test]
fn never_while_kept_awake() {
    assert!(!decide(ProjectUse {
        kept_awake: true,
        ..project(9_999.0)
    }));
}

#[test]
fn a_transcript_written_lately_keeps_it_awake() {
    let mut p = pane(Some("claude"), Some(Idle), Some(true), false);
    p.transcript_at = Some(NOW - 60.0);
    assert!(!should_hibernate(&project(9_999.0), &[p], AFTER, NOW));
}

// The pass.

#[test]
fn home_and_a_lone_project_never_hibernate() {
    let pass = AutoPass {
        after: AFTER,
        project_count: 1,
    };
    assert!(pass.candidates(&[project(9_999.0)], NOW).is_empty());
    let pass = AutoPass {
        after: AFTER,
        project_count: 2,
    };
    let home = ProjectUse {
        id: "H".into(),
        is_home: true,
        ..project(9_999.0)
    };
    assert_eq!(pass.candidates(&[home, project(9_999.0)], NOW), vec!["P"]);
    let off = AutoPass {
        after: 0.0,
        project_count: 2,
    };
    assert!(off.candidates(&[project(9_999.0)], NOW).is_empty());
}

#[test]
fn a_project_never_used_gets_a_full_window_first() {
    let pass = AutoPass {
        after: AFTER,
        project_count: 2,
    };
    let unseen = ProjectUse {
        last_used_at: None,
        ..project(0.0)
    };
    assert!(pass.candidates(&[unseen], NOW).is_empty());
}

#[test]
fn a_pass_runs_every_minute_and_is_given_up_after_five() {
    assert_eq!(PASS_EVERY, 60.0);
    assert_eq!(PASS_STALE, 300.0);
}

#[test]
fn typing_cancels_a_preparing_hibernate_and_clears_kept_awake() {
    let mut p = ProjectUse {
        kept_awake: true,
        ..project(9_999.0)
    };
    assert!(!note_input(&mut p, NOW));
    assert_eq!(p.last_used_at, Some(NOW));
    assert!(!p.kept_awake);
    let mut preparing = ProjectUse {
        preparing: true,
        ..project(9_999.0)
    };
    assert!(note_input(&mut preparing, NOW));
}

// Claude runs subagents in its own process; one still working after the
// main turn ended shows only in its own transcript.
#[test]
fn subagent_transcripts_count_as_activity() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".claude/projects/-w");
    std::fs::create_dir_all(dir.join("s-0001/subagents")).unwrap();
    std::fs::write(dir.join("s-0001.jsonl"), "{\"cwd\":\"/w\"}\n").unwrap();
    let agent = AgentInfo {
        harness: Harness::Claude,
        session: "s-0001".into(),
        cwd: Some("/w".into()),
        config: None,
    };
    let main = modification_date(home.path(), &agent).unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(dir.join("s-0001/subagents/agent-1.jsonl"), "{}\n").unwrap();
    let with_sub = modification_date(home.path(), &agent).unwrap();
    assert!(with_sub > main, "{with_sub} > {main}");
    let gone = AgentInfo {
        session: "s-0002".into(),
        ..agent
    };
    assert_eq!(modification_date(home.path(), &gone), None);
}
