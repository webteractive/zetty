//! Quitting an agent and bringing one back: the app's `AgentRelaunchTests`,
//! case for case, then the whole job on a scripted pane.

use std::io;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use zetty_agent_core::foreground::{PaneForeground, ProcessTable};
use zetty_agent_core::lines::typed;
use zetty_agent_core::relaunch::{
    AgentRelaunch, ClearKey, CodexBoxClearer, Finish, Quit, RelaunchJob, RelaunchTiming, Step,
    quit_for, run_relaunch, type_codex_quit,
};
use zetty_agent_core::seams::{Clock, Pane};
use zetty_agent_core::testing::{FakeClock, ScriptedPane};
use zetty_model::agents::Harness;

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/../../../Tests/ZettyCoreTests/Fixtures/promptbox/{name}.vt",
        env!("CARGO_MANIFEST_DIR")
    );
    String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned()
}

fn rule() -> String {
    "─".repeat(40)
}

// The way out, per harness

#[test]
fn claude_is_signalled_out_and_codex_is_typed_out() {
    assert_eq!(quit_for(&Harness::Claude), Some(Quit::Terminate));
    assert_eq!(quit_for(&Harness::Codex), Some(Quit::Typed("/quit")));
}

#[test]
fn a_harness_with_no_known_way_out_refuses_rather_than_guessing() {
    for kind in ["opencode", "aider", "gemini", "hermes"] {
        assert_eq!(quit_for(&Harness::Other(kind.into())), None);
    }
}

// Clearing Codex's composer before /quit

#[test]
fn an_empty_codex_composer_is_ready_for_the_quit_line() {
    assert_eq!(
        CodexBoxClearer::default().next(&fixture("codex-empty")),
        ClearKey::TypeQuit
    );
}

#[test]
fn a_codex_draft_is_cleared_line_by_line() {
    assert_eq!(
        CodexBoxClearer::default().next(&fixture("codex-draft")),
        ClearKey::ClearLine
    );
}

#[test]
fn a_working_codex_is_interrupted_before_its_composer_is_touched() {
    assert_eq!(
        CodexBoxClearer::default().next(&fixture("codex-working")),
        ClearKey::Interrupt
    );
}

#[test]
fn a_codex_question_that_survives_a_clear_is_dismissed() {
    let mut c = CodexBoxClearer::default();
    let q = fixture("codex-question");
    assert_eq!(c.next(&q), ClearKey::ClearLine);
    assert_eq!(c.next(&q), ClearKey::Dismiss);
    assert_eq!(c.next(&q), ClearKey::ClearLine);
}

#[test]
fn a_draft_that_shrinks_keeps_being_cleared() {
    let mut c = CodexBoxClearer::default();
    let (bold, reset) = ("\u{1B}[1m", "\u{1B}[0m");
    assert_eq!(
        c.next(&format!("{bold}› {reset}first\n  second\n  third")),
        ClearKey::ClearLine
    );
    assert_eq!(
        c.next(&format!("{bold}› {reset}first\n  second")),
        ClearKey::ClearLine
    );
    assert_eq!(
        c.next(&format!("{bold}› {reset}first")),
        ClearKey::ClearLine
    );
}

#[test]
fn no_composer_on_screen_is_dismissed() {
    assert_eq!(
        CodexBoxClearer::default().next("some full-screen dialog\n  Press enter to continue"),
        ClearKey::Dismiss
    );
}

// The relaunch, tick by tick

const T0: f64 = 1_000_000.0;

fn at(s: f64) -> f64 {
    T0 + s
}

fn claude_up() -> PaneForeground {
    PaneForeground::Tool {
        name: "claude".into(),
        pid: 4242,
    }
}

fn codex_up() -> PaneForeground {
    PaneForeground::Tool {
        name: "codex".into(),
        pid: 5151,
    }
}

fn claude_restart() -> AgentRelaunch {
    AgentRelaunch::new(
        Harness::Claude,
        Harness::Claude,
        Quit::Terminate,
        T0,
        &RelaunchTiming::default(),
    )
}

fn no() -> bool {
    false
}

fn yes() -> bool {
    true
}

#[test]
fn claude_is_signalled_once_then_resumed_once_the_shell_is_back() {
    let mut r = claude_restart();
    assert_eq!(r.step(&claude_up(), at(0.0), &no), Step::Terminate(4242));
    assert_eq!(r.step(&claude_up(), at(0.5), &no), Step::Wait);
    assert_eq!(r.step(&PaneForeground::Shell, at(1.5), &no), Step::SendLine);
    assert_eq!(r.step(&PaneForeground::Shell, at(2.0), &no), Step::Wait);
}

#[test]
fn an_unreadable_foreground_never_sends_the_line() {
    let mut r = claude_restart();
    r.step(&claude_up(), at(0.0), &no);
    for tick in 1..=20 {
        assert_eq!(
            r.step(&PaneForeground::Unknown, at(tick as f64 * 0.5), &no),
            Step::Wait
        );
    }
}

#[test]
fn an_agent_that_never_quits_times_out_without_sending_the_line() {
    let mut r = claude_restart();
    r.step(&claude_up(), at(0.0), &no);
    assert_eq!(r.step(&claude_up(), at(29.0), &no), Step::Wait);
    assert_eq!(
        r.step(&claude_up(), at(30.0), &no),
        Step::Finish(Finish::DidNotQuit)
    );
    assert_eq!(r.step(&PaneForeground::Shell, at(31.0), &no), Step::Wait);
}

#[test]
fn coming_back_gets_its_own_budget() {
    let mut r = claude_restart();
    r.step(&claude_up(), at(0.0), &no);
    assert_eq!(
        r.step(&PaneForeground::Shell, at(25.0), &no),
        Step::SendLine
    );
    assert_eq!(r.step(&PaneForeground::Shell, at(60.0), &no), Step::Wait);
    assert_eq!(
        r.step(&PaneForeground::Shell, at(85.0), &no),
        Step::Finish(Finish::DidNotComeBack)
    );
}

#[test]
fn the_agent_must_stay_up_and_draw_its_input_before_the_cover_lifts() {
    let mut r = claude_restart();
    r.step(&claude_up(), at(0.0), &no);
    r.step(&PaneForeground::Shell, at(1.0), &no);
    for tick in 1..=4 {
        assert_eq!(
            r.step(&claude_up(), at(1.0 + tick as f64 * 0.5), &no),
            Step::Wait
        );
    }
    assert_eq!(r.step(&claude_up(), at(3.5), &no), Step::Wait);
    assert_eq!(
        r.step(&claude_up(), at(4.0), &yes),
        Step::Finish(Finish::Back)
    );
}

#[test]
fn an_agent_that_flickers_starts_counting_over() {
    let mut r = claude_restart();
    r.step(&claude_up(), at(0.0), &no);
    r.step(&PaneForeground::Shell, at(1.0), &no);
    for tick in 1..=4 {
        r.step(&claude_up(), at(1.0 + tick as f64 * 0.5), &yes);
    }
    assert_eq!(r.step(&PaneForeground::Shell, at(3.5), &yes), Step::Wait);
    assert_eq!(r.step(&claude_up(), at(4.0), &yes), Step::Wait);
}

#[test]
fn an_agent_seen_but_never_drawn_is_uncovered_at_the_deadline() {
    let mut r = claude_restart();
    r.step(&claude_up(), at(0.0), &no);
    r.step(&PaneForeground::Shell, at(1.0), &no);
    for tick in 1..=10 {
        r.step(&claude_up(), at(1.0 + tick as f64), &no);
    }
    assert_eq!(
        r.step(&claude_up(), at(61.0), &no),
        Step::Finish(Finish::Back)
    );
}

#[test]
fn codex_is_typed_out_and_its_enter_retried_once() {
    let mut r = AgentRelaunch::new(
        Harness::Codex,
        Harness::Codex,
        Quit::Typed("/quit"),
        T0,
        &RelaunchTiming::default(),
    );
    assert_eq!(r.step(&codex_up(), at(0.0), &no), Step::TypeQuit);
    assert_eq!(r.step(&codex_up(), at(2.0), &no), Step::Wait);
    assert_eq!(r.step(&codex_up(), at(3.0), &no), Step::RetryQuitEnter);
    assert_eq!(r.step(&codex_up(), at(4.0), &no), Step::Wait);
    assert_eq!(r.step(&PaneForeground::Shell, at(5.0), &no), Step::SendLine);
}

#[test]
fn a_handoff_waits_for_the_new_harness() {
    let mut r = AgentRelaunch::new(
        Harness::Claude,
        Harness::Codex,
        Quit::Terminate,
        T0,
        &RelaunchTiming::default(),
    );
    r.step(&claude_up(), at(0.0), &yes);
    r.step(&PaneForeground::Shell, at(1.0), &yes);
    for tick in 1..=6 {
        assert_eq!(
            r.step(&claude_up(), at(1.0 + tick as f64 * 0.5), &yes),
            Step::Wait
        );
    }
    for tick in 1..=4 {
        r.step(&codex_up(), at(5.0 + tick as f64 * 0.5), &yes);
    }
    assert_eq!(
        r.step(&codex_up(), at(8.0), &yes),
        Step::Finish(Finish::Back)
    );
}

#[test]
fn an_agent_already_gone_is_resumed_straight_away() {
    let mut r = claude_restart();
    assert_eq!(r.step(&PaneForeground::Shell, at(0.0), &no), Step::SendLine);
}

// Who is in front of the pane

const PS_ROWS: &str = "\
5000 1 5000 Ss ttys040 0:01.00 1024 -zsh
5001 5000 5001 S+ ttys040 0:01.00 1024 claude --resume abc
6000 1 6000 Ss+ ttys041 0:01.00 1024 -zsh
7000 1 7000 Ss ttys042 0:01.00 1024 -zsh
7001 7000 7001 Z+ ttys042 0:00.00 0 (claude)
8000 1 8000 Ss ttys043 0:01.00 1024 -zsh";

#[test]
fn the_foreground_names_the_agent_and_its_pid() {
    assert_eq!(
        ProcessTable::parse(PS_ROWS).foreground(5000),
        PaneForeground::Tool {
            name: "claude".into(),
            pid: 5001
        }
    );
}

#[test]
fn a_shell_in_front_is_said_so() {
    assert_eq!(
        ProcessTable::parse(PS_ROWS).foreground(6000),
        PaneForeground::Shell
    );
}

#[test]
fn what_cannot_be_read_is_unknown_not_the_shell() {
    let t = ProcessTable::parse(PS_ROWS);
    for pid in [9999, 8000, 7000] {
        assert_eq!(t.foreground(pid), PaneForeground::Unknown, "{pid}");
    }
    assert_eq!(
        ProcessTable::parse("").foreground(5000),
        PaneForeground::Unknown
    );
}

// The whole job on a scripted pane

/// A scripted pane whose agent comes up once `line` is typed into it.
struct Comes {
    inner: ScriptedPane,
    line: Vec<u8>,
    then: PaneForeground,
}

impl Pane for Comes {
    fn screen(&self) -> io::Result<String> {
        self.inner.screen()
    }
    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        if bytes == self.line.as_slice() {
            self.inner.set_foreground(self.then.clone());
        }
        self.inner.send(bytes)
    }
    fn foreground(&self) -> PaneForeground {
        self.inner.foreground()
    }
    fn detached_work(&self) -> bool {
        false
    }
}

fn job<'a>(
    pane: &'a dyn Pane,
    clock: &'a FakeClock,
    cancelled: &'a AtomicBool,
    kill: &'a dyn Fn(i32) -> bool,
    keeping_input: bool,
) -> RelaunchJob<'a> {
    RelaunchJob {
        pane,
        clock,
        old: Harness::Claude,
        returning: Harness::Claude,
        line: Some("cd '/w' && claude --resume 'abc'".into()),
        find_line: None,
        marker: "resume".into(),
        keeping_input,
        cancelled,
        kill,
    }
}

#[test]
fn a_held_draft_ends_kept_input_before_anything_is_sent() {
    let r = rule();
    let pane = ScriptedPane::new(vec![&format!("{r}\n❯ half a thought\n{r}\n")]);
    pane.set_foreground(claude_up());
    let clock = FakeClock::at(T0);
    let cancelled = AtomicBool::new(false);
    let killed = Mutex::new(Vec::new());
    let kill = |pid| {
        killed.lock().unwrap().push(pid);
        true
    };
    let end = run_relaunch(
        job(&pane, &clock, &cancelled, &kill, true),
        &RelaunchTiming::default(),
    );
    assert_eq!(end, Finish::KeptInput);
    assert!(pane.sent().is_empty());
    assert!(killed.lock().unwrap().is_empty());
}

#[test]
fn a_claude_restart_terminates_then_types_the_line_once() {
    let r = rule();
    let line = "cd '/w' && claude --resume 'abc'";
    let screen = format!("➜ w {line}\n{r}\n❯ \n{r}\n");
    let pane = Comes {
        inner: ScriptedPane::new(vec![&screen]),
        line: typed(line),
        then: claude_up(),
    };
    pane.inner.set_foreground(claude_up());
    let clock = FakeClock::at(T0);
    let cancelled = AtomicBool::new(false);
    let killed = Mutex::new(Vec::new());
    let kill = |pid| {
        killed.lock().unwrap().push(pid);
        // The agent quits on the signal.
        pane.inner.set_foreground(PaneForeground::Shell);
        true
    };
    let end = run_relaunch(
        job(&pane, &clock, &cancelled, &kill, true),
        &RelaunchTiming::default(),
    );
    assert_eq!(end, Finish::Back);
    assert_eq!(*killed.lock().unwrap(), vec![4242]);
    let sent = pane.inner.sent();
    assert_eq!(
        sent,
        vec![typed(line)],
        "the line exactly once, nothing else"
    );
}

#[test]
fn no_line_found_ends_before_anything_is_done() {
    let pane = ScriptedPane::new(vec!["$ "]);
    pane.set_foreground(claude_up());
    let clock = FakeClock::at(T0);
    let cancelled = AtomicBool::new(false);
    let kill = |_| panic!("nothing is killed without a way back");
    let mut j = job(&pane, &clock, &cancelled, &kill, false);
    j.line = None;
    j.find_line = Some(Box::new(|| None));
    assert_eq!(run_relaunch(j, &RelaunchTiming::default()), Finish::NoLine);
    assert!(pane.sent().is_empty());
}

#[test]
fn a_codex_quit_clears_a_draft_then_types_quit_and_its_enter_apart() {
    let (bold, reset) = ("\u{1B}[1m", "\u{1B}[0m");
    let pane = ScriptedPane::new(vec![
        &format!("{bold}› {reset}a draft"),
        &format!("{bold}› {reset}"),
    ]);
    let clock = FakeClock::at(T0);
    assert!(type_codex_quit(&pane, &clock, "/quit"));
    assert_eq!(
        pane.sent(),
        vec![b"\x15".to_vec(), b"/quit".to_vec(), b"\r".to_vec()]
    );
    assert!(
        clock.now() - T0 >= 0.6,
        "Ctrl-U settles, and the Enter waits"
    );
}

#[test]
fn a_codex_quit_never_types_into_a_screen_it_cannot_read() {
    let pane = ScriptedPane::new(vec![]);
    pane.push_unreadable();
    let clock = FakeClock::at(T0);
    assert!(!type_codex_quit(&pane, &clock, "/quit"));
    assert!(pane.sent().is_empty());
}
