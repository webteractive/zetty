//! Handoffs: the app's `HandoffCompactionTests`, `HibernationPreparationTests`
//! and `HandoffWakeTests`, case for case.

use std::collections::BTreeSet;

use zetty_model::Id;
use zetty_model::agents::{Harness, quote};
use zetty_model::handoff::{
    Outcome, PaneResult, Preparation, WAKE_LINE, WakeChoice, compaction_line, has_compacted,
    has_reply, needs_compaction, title, wake_plan,
};

const GEMINI: fn() -> Harness = || Harness::Other("gemini".into());

#[test]
fn claude_compacts_with_handoff_instructions_and_codex_without() {
    let claude = compaction_line(&Harness::Claude).unwrap();
    assert!(claude.starts_with("/compact Write this summary as a handoff"));
    for phrase in ["remembers nothing", "full path", "next steps", "secrets"] {
        assert!(claude.contains(phrase), "{phrase}");
    }
    assert_eq!(
        compaction_line(&Harness::Codex).as_deref(),
        Some("/compact")
    );
    assert_eq!(compaction_line(&GEMINI()), None);
}

#[test]
fn claude_instruction_is_one_short_line() {
    let line = compaction_line(&Harness::Claude).unwrap();
    assert!(!line.contains('\n'));
    assert!(line.chars().count() < 500);
}

/// The mod types the same instructions (`/z-hibernate --self`).
#[test]
fn the_mod_compacts_with_the_same_instructions() {
    let panes = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../Mods/zetty-bridge/hooks/panes.ts"
    ))
    .unwrap();
    let start = panes.find("export const HANDOFF_INSTRUCTIONS = ").unwrap();
    let decl = &panes[start + "export const HANDOFF_INSTRUCTIONS = ".len()..];
    let literal = &decl[..decl.find("\n\n").unwrap()];
    let joined: String = literal.split('\'').skip(1).step_by(2).collect();
    assert_eq!(
        format!("/compact {joined}"),
        compaction_line(&Harness::Claude).unwrap()
    );
}

#[test]
fn a_compaction_is_finished_when_the_transcript_says_so() {
    let claude_done = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"/compact Write this summary as a handoff\"}}\n\
                       {\"type\":\"system\",\"subtype\":\"compact_boundary\",\"content\":\"Conversation compacted\"}";
    assert!(has_compacted(&Harness::Claude, claude_done));
    let codex_done = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_started\"}}\n\
                      {\"type\":\"compacted\",\"payload\":{\"message\":\"…\"}}";
    assert!(has_compacted(&Harness::Codex, codex_done));
}

#[test]
fn the_request_alone_is_not_a_compaction() {
    let asked = r#"{"type":"user","message":{"role":"user","content":"/compact please, compact_boundary"}}"#;
    assert!(!has_compacted(&Harness::Claude, asked));
    assert!(!has_compacted(&Harness::Codex, asked));
    assert!(!has_compacted(&Harness::Claude, r#"{"type":"compacted"}"#));
    assert!(!has_compacted(&Harness::Claude, "compact\n{half a line"));
    assert!(!has_compacted(&GEMINI(), r#"{"type":"compacted"}"#));
}

const BOUNDARY: &str =
    r#"{"type":"system","subtype":"compact_boundary","content":"Conversation compacted"}"#;
const SUMMARY: &str =
    r#"{"type":"user","isCompactSummary":true,"message":{"role":"user","content":"Summary"}}"#;
const REPLY: &str = r#"{"type":"assistant","message":{"role":"assistant","content":[]}}"#;

#[test]
fn a_conversation_compacted_and_not_added_to_needs_no_compaction() {
    let compact = [REPLY, BOUNDARY, SUMMARY].join("\n");
    assert!(!needs_compaction(&Harness::Claude, &compact));
    let asked = format!(
        "{compact}\n{}",
        r#"{"type":"user","message":{"role":"user","content":"hello?"}}"#
    );
    assert!(!needs_compaction(&Harness::Claude, &asked));
    let codex = "{\"type\":\"compacted\",\"payload\":{}}\n{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\"}}";
    assert!(!needs_compaction(&Harness::Codex, codex));
}

#[test]
fn one_that_has_grown_since_or_was_never_compacted_does() {
    let grown = [BOUNDARY, SUMMARY, REPLY].join("\n");
    assert!(needs_compaction(&Harness::Claude, &grown));
    assert!(needs_compaction(&Harness::Claude, REPLY));
    let twice = [BOUNDARY, REPLY, BOUNDARY, SUMMARY].join("\n");
    assert!(!needs_compaction(&Harness::Claude, &twice));
    let codex = "{\"type\":\"compacted\",\"payload\":{}}\n{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}";
    assert!(needs_compaction(&Harness::Codex, codex));
}

fn ids() -> (Id, Id, Id) {
    (Id::random(), Id::random(), Id::random())
}

fn preparation(claude: Id, codex: Id, shell: Id) -> Preparation {
    Preparation::new(
        Id::random(),
        [claude, codex, shell].into(),
        [claude, codex].into(),
    )
}

#[test]
fn a_project_is_put_away_only_once_every_agent_has_compacted() {
    let (claude, codex, shell) = ids();
    let mut p = preparation(claude, codex, shell);
    assert_eq!(p.finish(claude, &PaneResult::Compacted), None);
    assert!(p.is_writing(claude), "done, and waiting on the other");
    assert_eq!(
        p.finish(codex, &PaneResult::Compacted),
        Some(Outcome::PutAway([claude, codex].into()))
    );
}

#[test]
fn one_failure_leaves_the_project_awake() {
    let (claude, codex, shell) = ids();
    let mut p = preparation(claude, codex, shell);
    assert_eq!(
        p.finish(
            claude,
            &PaneResult::Failed("its prompt box holds a draft".into())
        ),
        Some(Outcome::LeftAwake {
            pane: claude,
            reason: "its prompt box holds a draft".into()
        })
    );
}

#[test]
fn a_pane_not_waited_on_changes_nothing() {
    let (claude, codex, shell) = ids();
    let mut p = preparation(claude, codex, shell);
    assert_eq!(p.finish(shell, &PaneResult::Compacted), None);
    assert!(!p.is_writing(shell));
    let _ = p.finish(claude, &PaneResult::Compacted);
    assert_eq!(p.finish(claude, &PaneResult::Failed("late".into())), None);
}

#[test]
fn panes_with_nothing_to_hand_off_are_no_failure() {
    let (claude, codex, shell) = ids();
    let mut p = preparation(claude, codex, shell);
    assert_eq!(p.finish(codex, &PaneResult::Skipped), None);
    assert_eq!(
        p.finish(claude, &PaneResult::Compacted),
        Some(Outcome::PutAway([claude].into()))
    );
    let mut nothing = preparation(claude, codex, shell);
    let _ = nothing.finish(claude, &PaneResult::Skipped);
    assert_eq!(
        nothing.finish(codex, &PaneResult::Skipped),
        Some(Outcome::PutAway(BTreeSet::new()))
    );
}

#[test]
fn a_pane_added_or_closed_since_ends_the_attempt() {
    let (claude, codex, shell) = ids();
    let p = preparation(claude, codex, shell);
    assert!(p.describes(&[shell, codex, claude].into()));
    assert!(!p.describes(&[claude, codex].into()));
    assert!(!p.describes(&[claude, codex, shell, Id::random()].into()));
}

#[test]
fn a_claude_transcript_has_a_conversation_once_claude_has_replied() {
    let cleared = "{\"type\":\"last-prompt\",\"sessionId\":\"s\"}\n\
                   {\"type\":\"user\",\"isMeta\":true,\"message\":{\"role\":\"user\",\"content\":\"<local-command-stdout></local-command-stdout>\"}}";
    assert!(!has_reply(&Harness::Claude, cleared));
    assert!(has_reply(&Harness::Claude, &format!("{cleared}\n{REPLY}")));
}

#[test]
fn a_codex_rollout_has_a_conversation_once_codex_has_replied() {
    let fresh = "{\"type\":\"session_meta\",\"payload\":{\"id\":\"s\",\"cwd\":\"/p\"}}\n\
                 {\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"developer\",\"content\":[]}}\n\
                 {\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[]}}";
    assert!(!has_reply(&Harness::Codex, fresh));
    let replied = format!(
        "{fresh}\n{}",
        r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[]}}"#
    );
    assert!(has_reply(&Harness::Codex, &replied));
}

#[test]
fn only_a_real_reply_counts() {
    let quoted = r#"{"type":"user","message":{"role":"user","content":"is \"type\":\"assistant\" a thing?"}}"#;
    assert!(!has_reply(&Harness::Claude, quoted));
    assert!(!has_reply(&Harness::Claude, "assistant\n{broken"));
    assert!(!has_reply(&GEMINI(), r#"{"type":"assistant"}"#));
}

#[test]
fn a_claude_conversation_is_named_by_its_latest_title() {
    let transcript = "{\"type\":\"ai-title\",\"aiTitle\":\"Importer review\"}\n\
                      {\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"what is an ai-title?\"}}\n\
                      {\"type\":\"ai-title\",\"aiTitle\":\"Importer.swift retry logic\"}\n\
                      {\"type\":\"last-prompt\",\"lastPrompt\":\"/compact\"}";
    assert_eq!(
        title(&Harness::Claude, transcript).as_deref(),
        Some("Importer.swift retry logic")
    );
    assert_eq!(
        title(&Harness::Claude, r#"{"type":"ai-title","aiTitle":"  "}"#),
        None
    );
    assert_eq!(title(&Harness::Claude, r#"{"type":"user"}"#), None);
    assert_eq!(title(&Harness::Codex, transcript), None);
}

const RESUME: &str = "cd '/Users/me/app' && claude --resume 'abc-123'";
const FRESH: &str = "cd '/Users/me/app' && claude";

fn plan(choice: WakeChoice, exists: bool) -> Option<String> {
    wake_plan(choice, exists, Some(RESUME.into()), Some(FRESH.into()))
}

#[test]
fn a_pane_wakes_by_resuming_its_compacted_conversation() {
    assert_eq!(
        plan(WakeChoice::Resume, true),
        Some(format!("{RESUME} {}", quote(WAKE_LINE)))
    );
}

#[test]
fn the_wake_line_is_a_single_quotable_line() {
    assert!(!WAKE_LINE.contains('\n') && !WAKE_LINE.contains('\''));
}

#[test]
fn a_gone_conversation_wakes_fresh_under_the_same_login() {
    assert_eq!(plan(WakeChoice::Resume, false).as_deref(), Some(FRESH));
}

#[test]
fn a_fresh_or_shell_choice_ignores_whether_the_conversation_is_there() {
    assert_eq!(plan(WakeChoice::Fresh, true).as_deref(), Some(FRESH));
    assert_eq!(plan(WakeChoice::Shell, false), None);
    assert_eq!(plan(WakeChoice::Shell, true), None);
}

#[test]
fn no_resume_line_is_a_plain_shell_even_when_the_conversation_is_gone() {
    assert_eq!(
        wake_plan(WakeChoice::Resume, false, None, Some(FRESH.into())),
        None
    );
    assert_eq!(
        wake_plan(WakeChoice::Fresh, true, Some(RESUME.into()), None),
        None
    );
}
