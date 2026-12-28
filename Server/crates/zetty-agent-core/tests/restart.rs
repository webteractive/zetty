//! Restart in place as one flow: the refusals, the busy gate, and a whole
//! restart reported through events (the app's `restartAgent` and
//! `startAgentRestart`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use zetty_agent_core::accounts::AccountList;
use zetty_agent_core::foreground::PaneForeground;
use zetty_agent_core::lines::typed;
use zetty_agent_core::relaunch::Finish;
use zetty_agent_core::restart::{AgentSessionRef, PaneFacts, RestartStart, Restarts};
use zetty_agent_core::seams::{CoreCtx, Event, JobKind, Pane};
use zetty_agent_core::testing::{FakeClock, RecordingEvents, ScriptedPane};
use zetty_model::agents::{AgentState, Harness};

const PANE: &str = "5F247B60-0000-4000-8000-000000000001";

fn rule() -> String {
    "─".repeat(40)
}

fn claude_up() -> PaneForeground {
    PaneForeground::Tool {
        name: "claude".into(),
        pid: 4242,
    }
}

fn facts(status: Option<AgentState>, session: Option<&str>, cwd: &str) -> PaneFacts {
    PaneFacts {
        pane: PANE.into(),
        harness: Some(Harness::Claude),
        status,
        session: session.map(|id| AgentSessionRef {
            id: id.into(),
            cwd: Some(cwd.into()),
        }),
        spawned_account: None,
        running_account: None,
        cwd: Some(cwd.into()),
    }
}

struct World {
    pane: Arc<ScriptedPane>,
    events: Arc<RecordingEvents>,
    ctx: Arc<CoreCtx>,
    _home: tempfile::TempDir,
}

fn world() -> World {
    let home = tempfile::tempdir().unwrap();
    let pane = Arc::new(ScriptedPane::new(vec!["$ "]));
    pane.set_foreground(claude_up());
    let events = Arc::new(RecordingEvents::default());
    let killed_pane = pane.clone();
    let ctx = Arc::new(CoreCtx {
        clock: Arc::new(FakeClock::at(1_000_000.0)),
        events: events.clone(),
        home: home.path().to_path_buf(),
        accounts: AccountList::default(),
        // Claude quits on the signal.
        kill: Arc::new(move |pid| {
            assert_eq!(pid, 4242);
            killed_pane.set_foreground(PaneForeground::Shell);
            true
        }),
    });
    World {
        pane,
        events,
        ctx,
        _home: home,
    }
}

fn start(w: &World, f: PaneFacts, force: bool) -> RestartStart {
    let pane: Arc<dyn Pane> = w.pane.clone();
    Restarts::default().start(f, force, false, pane, w.ctx.clone())
}

/// Every event until the restart finishes (a few seconds at most).
fn until_finished(events: &RecordingEvents) -> Vec<Event> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        seen.extend(events.taken());
        if seen.iter().any(|e| matches!(e, Event::JobFinished { .. })) {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the restart never finished: {seen:?}");
}

#[test]
fn a_running_turn_is_declined_without_force() {
    let w = world();
    let got = start(
        &w,
        facts(Some(AgentState::Running), Some("abc"), "/w"),
        false,
    );
    assert_eq!(got, RestartStart::Declined);
    assert!(w.pane.sent().is_empty());
    assert!(w.events.taken().is_empty());
}

// R6: only `running` asks for --force; an agent waiting on a person is not
// in the middle of anything.
#[test]
fn needs_attention_is_not_declined() {
    let w = world();
    let got = start(
        &w,
        facts(Some(AgentState::NeedsAttention), Some("abc"), "/w"),
        false,
    );
    assert_eq!(got, RestartStart::Started);
}

#[test]
fn a_second_restart_is_refused_while_one_runs() {
    let w = world();
    // The agent never quits, so the first restart is still running.
    let ctx = Arc::new(CoreCtx {
        kill: Arc::new(|_| true),
        clock: Arc::new(SlowClock),
        ..CoreCtx::clone(&w.ctx)
    });
    let restarts = Restarts::default();
    let pane: Arc<dyn Pane> = w.pane.clone();
    let f = || facts(Some(AgentState::Idle), Some("abc"), "/w");
    assert_eq!(
        restarts.start(f(), false, false, pane.clone(), ctx.clone()),
        RestartStart::Started
    );
    assert!(restarts.is_restarting(PANE));
    assert_eq!(
        restarts.start(f(), false, false, pane, ctx),
        RestartStart::Refused("the agent in pane 5f247b60 is already restarting".into())
    );
    restarts.cancel(PANE);
}

/// A real-time clock, so a restart stays in flight while the test looks.
struct SlowClock;

impl zetty_agent_core::seams::Clock for SlowClock {
    fn now(&self) -> f64 {
        0.0
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d.min(Duration::from_millis(20)));
    }
}

#[test]
fn a_pane_not_running_claude_or_codex_is_refused() {
    let w = world();
    let mut f = facts(None, Some("abc"), "/w");
    f.harness = Some(Harness::Other("aider".into()));
    assert_eq!(
        start(&w, f, false),
        RestartStart::Refused("pane 5f247b60 is not running Claude or Codex".into())
    );
}

#[test]
fn no_session_and_no_transcript_is_refused() {
    let w = world();
    assert_eq!(
        start(&w, facts(None, None, "/nowhere"), false),
        RestartStart::Refused("No session to resume was found for this pane.".into())
    );
    assert!(w.pane.sent().is_empty());
}

#[test]
fn a_restart_reports_started_then_back() {
    let w = world();
    let line = "cd '/w' && claude --resume 'abc'";
    w.pane.when_sent(typed(line), claude_up());
    w.pane
        .push_screen(&format!("➜ w {line}\n{r}\n❯ \n{r}\n", r = rule()));
    assert_eq!(
        start(&w, facts(Some(AgentState::Idle), Some("abc"), "/w"), false),
        RestartStart::Started
    );
    let events = until_finished(&w.events);
    assert_eq!(
        events,
        vec![
            Event::JobStarted {
                pane: PANE.into(),
                job: JobKind::Restart,
            },
            Event::JobFinished {
                pane: PANE.into(),
                job: JobKind::Restart,
                finish: Finish::Back,
                message: None,
            },
        ]
    );
    assert_eq!(w.pane.sent(), vec![typed(line)]);
}

#[test]
fn an_agent_that_never_quits_says_so() {
    let w = world();
    let ctx = Arc::new(CoreCtx {
        kill: Arc::new(|_| true),
        ..CoreCtx::clone(&w.ctx)
    });
    let pane: Arc<dyn Pane> = w.pane.clone();
    let f = facts(Some(AgentState::Idle), Some("abc"), "/w");
    assert_eq!(
        Restarts::default().start(f, false, false, pane, ctx),
        RestartStart::Started
    );
    let last = until_finished(&w.events).pop().unwrap();
    assert_eq!(
        last,
        Event::JobFinished {
            pane: PANE.into(),
            job: JobKind::Restart,
            finish: Finish::DidNotQuit,
            message: Some("Claude did not quit, so nothing was resumed.".into()),
        }
    );
}

fn physical(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap()
}

// R8: hooks never said which conversation it is; Claude's store does.
#[test]
fn the_session_comes_from_the_transcript_when_hooks_never_said() {
    let w = world();
    let work = tempfile::tempdir().unwrap();
    let cwd = physical(work.path()).display().to_string();
    let slug: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let dir = w.ctx.home.join(".claude/projects").join(slug);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("0b5e7c1a-1111-4222-8333-444455556666.jsonl"),
        format!("{{\"type\":\"user\",\"cwd\":\"{cwd}\"}}\n"),
    )
    .unwrap();
    let line = format!("cd '{cwd}' && claude --resume '0b5e7c1a-1111-4222-8333-444455556666'");
    w.pane.when_sent(typed(&line), claude_up());
    w.pane
        .push_screen(&format!("➜ w {line}\n{r}\n❯ \n{r}\n", r = rule()));
    assert_eq!(
        start(&w, facts(Some(AgentState::Idle), None, &cwd), false),
        RestartStart::Started
    );
    let last = until_finished(&w.events).pop().unwrap();
    assert!(
        matches!(
            last,
            Event::JobFinished {
                finish: Finish::Back,
                ..
            }
        ),
        "{last:?}"
    );
    assert_eq!(w.pane.sent(), vec![typed(&line)]);
}

// A transcript filed under the folder's slug but recording another folder
// is not this pane's conversation (the slug rule is a guess).
#[test]
fn a_transcript_that_records_another_folder_is_not_used() {
    let w = world();
    let work = tempfile::tempdir().unwrap();
    let cwd = physical(work.path()).display().to_string();
    let slug: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let dir = w.ctx.home.join(".claude/projects").join(slug);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("0b5e7c1a-1111-4222-8333-444455556666.jsonl"),
        "{\"cwd\":\"/somewhere/else\"}\n",
    )
    .unwrap();
    assert_eq!(
        start(&w, facts(None, None, &cwd), false),
        RestartStart::Refused("No session to resume was found for this pane.".into())
    );
}
