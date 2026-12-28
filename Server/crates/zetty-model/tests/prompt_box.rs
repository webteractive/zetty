//! Reading an agent's prompt box off its screen: the app's `PromptBoxTests`,
//! case for case, on the same captured screens
//! (`Tests/ZettyCoreTests/Fixtures/promptbox`, claude 2.1.292, codex 0.160.1).

use zetty_model::agents::Harness;
use zetty_model::prompt_box::{
    CodexStopStep, Readiness, box_holds, box_is_empty, codex_composer, codex_stop_step,
    is_codex_composer_blank, is_codex_working, is_compacting, is_empty, is_empty_for, is_empty_vt,
    readiness, says_nothing_to_compact, shows_compacted, shows_input, tail,
};

fn rule() -> String {
    "─".repeat(40)
}

const FAINT: &str = "\u{1B}[2m";
const RESET: &str = "\u{1B}[0m";
const BOLD: &str = "\u{1B}[1m";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/../../../Tests/ZettyCoreTests/Fixtures/promptbox/{name}.vt",
        env!("CARGO_MANIFEST_DIR")
    );
    String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned()
}

#[test]
fn an_empty_claude_box_is_empty() {
    let r = rule();
    assert!(is_empty(&format!(
        "output\n{r}\n❯ \n{r}\n  ? for shortcuts"
    )));
}

#[test]
fn a_draft_is_not_empty() {
    let r = rule();
    assert!(!is_empty(&format!("{r}\n❯ fix the tests\n{r}")));
}

#[test]
fn a_question_menu_is_not_empty() {
    assert!(!is_empty("Do you want to proceed?\n❯ 1. Yes\n  2. No"));
}

#[test]
fn a_screen_with_no_box_is_not_empty() {
    assert!(!is_empty("$ ls\nREADME.md"));
    assert!(!is_empty(""));
}

#[test]
fn the_last_box_on_the_screen_decides() {
    let r = rule();
    let earlier = format!("{r}\n❯ \n{r}");
    assert!(!is_empty(&format!("{earlier}\nreply\n{r}\n❯ draft\n{r}")));
}

#[test]
fn a_faint_placeholder_is_still_empty_but_a_faint_chip_is_a_draft() {
    let r = rule();
    let boxed = |inner: &str| format!("{r}\n❯ {FAINT}{inner}{RESET}\n{r}");
    for placeholder in [
        "Try \"fix lint errors\"",
        "Message @researcher…",
        "deploy to both",
    ] {
        assert!(is_empty_vt(&boxed(placeholder)), "{placeholder}");
    }
    assert!(!is_empty_vt(&boxed("[Pasted text #1]")));
    assert!(!is_empty_vt(&boxed("[Image #1]")));
    for hint in [
        "Press up to edit queued messages",
        "Press Enter to edit the selected message, or up again for history",
        "Press up to select a queued message",
    ] {
        assert!(!is_empty_vt(&boxed(hint)), "{hint}");
    }
    assert!(!is_empty_vt(&format!(
        "{r}\n❯ fix {FAINT}the tests{RESET}\n{r}"
    )));
}

#[test]
fn a_colour_is_not_mistaken_for_faint() {
    let r = rule();
    let grey = "\u{1B}[38;2;136;136;136m";
    assert!(!is_empty_vt(&format!("{r}\n❯ {grey}typed{RESET}\n{r}")));
    let indexed = "\u{1B}[38;5;2m";
    assert!(!is_empty_vt(&format!("{r}\n❯ {indexed}typed{RESET}\n{r}")));
}

#[test]
fn the_captured_claude_fixtures_read_as_expected() {
    assert!(is_empty_for(&fixture("claude-empty"), &Harness::Claude));
    for name in ["claude-draft", "claude-question"] {
        assert!(!is_empty_for(&fixture(name), &Harness::Claude), "{name}");
    }
    assert!(is_empty_for(&fixture("claude-working"), &Harness::Claude));
}

#[test]
fn the_captured_codex_fixtures_read_as_expected() {
    assert!(is_empty_for(&fixture("codex-empty"), &Harness::Codex));
    for name in ["codex-draft", "codex-question", "codex-working"] {
        assert!(!is_empty_for(&fixture(name), &Harness::Codex), "{name}");
    }
}

#[test]
fn a_harness_with_no_reader_is_never_empty() {
    let r = rule();
    assert!(!is_empty_for(
        &format!("{r}\n❯ \n{r}"),
        &Harness::Other("aider".into())
    ));
}

#[test]
fn one_harnesses_box_is_not_read_as_anothers() {
    let r = rule();
    assert!(!is_empty_for(&format!("{r}\n❯ \n{r}"), &Harness::Codex));
    assert!(!is_empty_for("› ", &Harness::Claude));
}

#[test]
fn only_the_tail_of_a_long_history_is_read() {
    let short = "─".repeat(8);
    let boxed = format!("{short}\n❯ \n{short}\n");
    let history = format!("{}\nscrollback\n{boxed}", "x".repeat(500));
    let t = tail(history.as_bytes(), 60);
    assert_eq!(t, boxed);
    assert!(is_empty(&t));
    assert_eq!(tail(boxed.as_bytes(), 60), boxed);
}

#[test]
fn a_codex_with_a_terminal_still_running_is_not_at_rest() {
    let composer = format!("{BOLD}› {RESET}{FAINT}Ask Codex to do anything{RESET}");
    assert!(is_empty_for(
        &format!("• started\n{composer}\n  status"),
        &Harness::Codex
    ));
    assert!(!is_empty_for(
        &format!(
            "• started\n  {FAINT}1 background terminal running · /ps to view{RESET}\n{composer}"
        ),
        &Harness::Codex
    ));
    assert!(is_empty_for(
        &format!("› start a background terminal that keeps running\n• started\n{composer}"),
        &Harness::Codex
    ));
}

#[test]
fn a_codex_at_rest_with_a_terminal_running_is_not_empty() {
    assert!(!is_empty_for(&fixture("codex-background"), &Harness::Codex));
}

#[test]
fn an_empty_box_is_ready_for_a_line() {
    assert_eq!(
        readiness(&fixture("claude-empty"), &Harness::Claude),
        Readiness::Ready
    );
    assert_eq!(
        readiness(&fixture("codex-empty"), &Harness::Codex),
        Readiness::Ready
    );
}

#[test]
fn a_draft_or_a_question_blocks_it() {
    for name in ["claude-draft", "claude-question"] {
        assert_eq!(
            readiness(&fixture(name), &Harness::Claude),
            Readiness::Blocked,
            "{name}"
        );
    }
    for name in ["codex-draft", "codex-question"] {
        assert_eq!(
            readiness(&fixture(name), &Harness::Codex),
            Readiness::Blocked,
            "{name}"
        );
    }
    assert_eq!(
        readiness("nothing recognisable", &Harness::Claude),
        Readiness::Blocked
    );
    assert_eq!(
        readiness(&fixture("claude-empty"), &Harness::Other("gemini".into())),
        Readiness::Blocked
    );
}

#[test]
fn only_codex_shows_a_turn_running() {
    assert_eq!(
        readiness(&fixture("codex-working"), &Harness::Codex),
        Readiness::Working
    );
    assert_eq!(
        readiness(&fixture("claude-working"), &Harness::Claude),
        Readiness::Ready
    );
}

#[test]
fn a_codex_with_a_terminal_running_can_still_be_asked() {
    assert_eq!(
        readiness(&fixture("codex-background"), &Harness::Codex),
        Readiness::Ready
    );
}

#[test]
fn a_working_codex_box_with_a_draft_is_not_empty() {
    // Working outranks readiness; what is in the composer was still typed.
    assert!(box_is_empty(&fixture("codex-working"), &Harness::Codex));
    assert!(!box_is_empty(&fixture("codex-draft"), &Harness::Codex));
    assert!(box_is_empty(&fixture("claude-empty"), &Harness::Claude));
}

#[test]
fn compacting_is_read_off_the_bottom_of_the_screen() {
    let claude = "⏺ OK\n\n✢ Compacting conversation… (3s · ↓ 324 tokens)\n────\n❯ \n────\n";
    assert!(is_compacting(claude));
    assert!(is_compacting(
        "• Compacting context (7s • esc to interrupt)\n› \n"
    ));
    assert!(!is_compacting(
        "  ⎿  Compacted (ctrl+o to see full summary)\n────\n❯ \n────\n"
    ));
    let old = format!("✢ Compacting conversation…\n{}❯ \n", "line\n".repeat(40));
    assert!(!is_compacting(&old));
}

#[test]
fn window_counts_up_from_the_input_line() {
    let r = rule();
    let screen = format!(
        "❯ /compact Write this summary as a handoff\n\
         ✳ Compacting conversation… (40s · ↓ 2.1k tokens)\n\
         \x20 ⎿  Tip: Hit shift+tab to cycle between manual mode, auto-accept edit mode,\n\
         \x20    and plan mode\n\
         warden .env: 1 problem · ~/.secrets: 1 problem [ Open /env ][ Hide ]\n\
         \x20 warn   exposed   A_KEY was written…\n\
         \x20 warn   exposed   B_KEY was written…\n\
         \x20                                         new task? /clear to save 157.1k tokens\n\
         {r}\n\
         ❯\u{A0}\n\
         {r}\n\
         \x20 ⚠ hydra: rule matched: shell-navigation\n\
         \x20 Opus 5.5 | ~/AI/warden | main | effort: high | ctx: 16%\n\
         \x20 ⏵⏵ bypass permissions on (shift+tab to cycle)\n\
         \x20 background: 1 task running"
    );
    assert!(is_compacting(&screen));
    assert!(!shows_compacted(&screen));
    let working = "✳ Compacting conversation… (40s · ↓ 2.1k tokens)";
    let done = screen.replace(working, "  ⎿  Compacted (ctrl+o to see full summary)");
    assert!(shows_compacted(&done));
    assert!(!is_compacting(&done));
    let declined = screen.replace(working, "  ⎿  Not enough messages to compact.");
    assert!(says_nothing_to_compact(&declined));
}

#[test]
fn nothing_to_compact_is_read_off_the_bottom_of_the_screen() {
    let declined = "❯ /compact Write this summary as a handoff\n  ⎿  Not enough messages to compact.\n────\n❯ \n────\n";
    assert!(says_nothing_to_compact(declined));
    assert!(!says_nothing_to_compact(
        "  ⎿  Compacted (ctrl+o to see full summary)\n❯ \n"
    ));
    let old = format!(
        "  ⎿  Not enough messages to compact.\n{}❯ \n",
        "line\n".repeat(40)
    );
    assert!(!says_nothing_to_compact(&old));
}

#[test]
fn a_crlf_screen_reads_like_an_lf_one() {
    let r = rule();
    assert!(is_empty(&format!("output\r\n{r}\r\n❯ \r\n{r}\r\n")));
    assert!(!is_empty(&format!("{r}\r\n❯ draft\r\n{r}")));
}

#[test]
fn a_codex_at_rest_with_a_terminal_running_can_be_stopped() {
    let screen = fixture("codex-background");
    assert!(!is_empty_for(&screen, &Harness::Codex));
    assert_eq!(codex_stop_step(&screen), CodexStopStep::Stop);
}

#[test]
fn a_working_codex_is_interrupted_first() {
    assert_eq!(
        codex_stop_step(&fixture("codex-working")),
        CodexStopStep::Interrupt
    );
    assert!(is_codex_working(&fixture("codex-working")));
}

#[test]
fn a_codex_with_nothing_running_is_left_alone() {
    assert_eq!(
        codex_stop_step(&fixture("codex-empty")),
        CodexStopStep::Nothing
    );
    assert_eq!(
        codex_stop_step(&fixture("codex-question")),
        CodexStopStep::Nothing
    );
    assert_eq!(codex_stop_step("$ ls\nREADME.md"), CodexStopStep::Nothing);
}

// `/stop` typed after a draft would be submitted WITH it, as a prompt.
#[test]
fn stop_is_never_typed_onto_a_draft() {
    let indicator =
        format!("  {FAINT}1 background terminal running · /ps to view · /stop to close{RESET}");
    assert_eq!(
        codex_stop_step(&format!("{indicator}\n{BOLD}› {RESET}refactor the parser")),
        CodexStopStep::Nothing
    );
    assert_eq!(
        codex_stop_step(&format!(
            "{indicator}\n{BOLD}› {RESET}{FAINT}Ask Codex to do anything{RESET}"
        )),
        CodexStopStep::Stop
    );
}

#[test]
fn codex_s_composer_runs_on_below_its_line_without_faint_text() {
    let screen = format!("Codex\n{BOLD}› {RESET}fix the\n  parser\n  {FAINT}gpt · /tmp/x{RESET}\n");
    assert_eq!(
        codex_composer(&screen).as_deref(),
        Some("› fix the\nparser")
    );
    assert!(!is_codex_composer_blank(&screen));
    assert_eq!(codex_composer("$ ls"), None);
}

#[test]
fn a_harness_shows_its_input_once_its_box_is_drawn() {
    let r = rule();
    let typed = "➜  work cd '/tmp/work' && claude --resume 'a1b2' 'This project was hibernated…'";
    assert!(!shows_input(typed, &Harness::Claude, Some("resume")));
    // Working on the first message: the box is drawn, and empty or not it counts.
    let up =
        format!("{typed}\n⏺ Back after the hibernate.\n{r}\n❯ \n{r}\n  ⏵⏵ bypass permissions on");
    assert!(shows_input(&up, &Harness::Claude, Some("resume")));
    // A shell prompt drawn with the same glyph has no rules around it.
    assert!(!shows_input("❯ cd work\n❯ ", &Harness::Claude, None));
    assert!(shows_input(
        "Codex\n› \n  ? for shortcuts",
        &Harness::Codex,
        None
    ));
    assert!(!shows_input(
        "➜  work codex resume 'a1b2'",
        &Harness::Codex,
        Some("resume")
    ));
}

#[test]
fn the_old_agents_box_above_the_resume_line_does_not_count() {
    let r = rule();
    let old = format!(
        "{r}\n❯ \n{r}\nResume this session with:\nclaude --resume a1b2\n➜  work claude --resume 'a1b2'"
    );
    assert!(!shows_input(&old, &Harness::Claude, Some("resume")));
    assert!(shows_input(
        &format!("{old}\n{r}\n❯ \n{r}"),
        &Harness::Claude,
        Some("resume")
    ));
}

#[test]
fn a_quit_line_sitting_in_the_box_is_seen() {
    let codex = "  Worked for 23s\n› /quit\n  GPT-6 high · /tmp/x\n";
    assert!(box_holds(codex, &Harness::Codex, "/quit"));
    let claude = "⏺ done\n────────\n❯ /exit\n────────\n  Opus | /tmp/x\n";
    assert!(box_holds(claude, &Harness::Claude, "/exit"));
}

#[test]
fn anything_else_in_the_box_is_not_the_quit_line() {
    assert!(!box_holds("› \n", &Harness::Codex, "/quit"));
    assert!(!box_holds("› /quit now\n", &Harness::Codex, "/quit"));
    assert!(!box_holds(
        "────────\n❯ \n────────\n",
        &Harness::Claude,
        "/exit"
    ));
}

// After the agent has quit the screen is a shell, and an Enter there would
// type into it.
#[test]
fn a_shell_is_not_a_box_holding_the_line() {
    assert!(!box_holds(
        "➜  h1 /exit\n❯ /exit\n",
        &Harness::Claude,
        "/exit"
    ));
    assert!(!box_holds("➜  h1 \n", &Harness::Codex, "/quit"));
}
