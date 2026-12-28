//! Handing a pane's work to a fresh session (the app's
//! `TerminalViewController+AgentHandoff` and `PendingBrief`), plus the
//! brief-only mode `zetty move` uses.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use zetty_agent_core::accounts::AccountList;
use zetty_agent_core::foreground::PaneForeground;
use zetty_agent_core::lines::{ResumeLogin, brief_path, launch_line, typed, write_prompt};
use zetty_agent_core::pane_handoff::{
    HandoffMode, HandoffRequest, HandoffStart, Handoffs, PendingBrief, STALE_AFTER,
    sweep_stale_briefs,
};
use zetty_agent_core::relaunch::Finish;
use zetty_agent_core::restart::{AgentSessionRef, PaneFacts, Restarts};
use zetty_agent_core::seams::{CoreCtx, Event, JobKind, Pane};
use zetty_agent_core::testing::{FakeClock, RecordingEvents, ScriptedPane};
use zetty_model::agents::{AgentState, Harness};

// PendingBrief, as the app's tests have it.

#[test]
fn a_claude_brief_goes_after_its_first_turn_not_at_its_start() {
    let mut b = PendingBrief::new(PathBuf::from("/b.md"), Harness::Claude);
    assert!(!b.observe(AgentState::Idle));
    assert!(!b.observe(AgentState::Running));
    assert!(b.observe(AgentState::Idle));
}

#[test]
fn a_codex_brief_goes_at_its_first_turn_ended() {
    let mut b = PendingBrief::new(PathBuf::from("/b.md"), Harness::Codex);
    assert!(b.observe(AgentState::Idle));
}

#[test]
fn a_brief_outlives_the_permission_prompt_to_read_it() {
    let mut b = PendingBrief::new(PathBuf::from("/b.md"), Harness::Claude);
    b.observe(AgentState::Running);
    assert!(!b.observe(AgentState::NeedsAttention));
    assert!(b.observe(AgentState::Idle));
}

#[test]
fn a_brief_goes_when_the_session_ends_unread() {
    let mut b = PendingBrief::new(PathBuf::from("/b.md"), Harness::Claude);
    assert!(b.observe(AgentState::Ended));
}

// The flow.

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

/// The agent writes its brief when asked to: a pane that does what the
/// write prompt says.
struct Writer {
    inner: ScriptedPane,
    brief: PathBuf,
}

impl Pane for Writer {
    fn screen(&self) -> io::Result<String> {
        self.inner.screen()
    }
    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        if String::from_utf8_lossy(bytes).contains("Write a handoff brief") {
            std::fs::write(&self.brief, "# Brief\nthe next step\n").unwrap();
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

struct World {
    pane: Arc<Writer>,
    events: Arc<RecordingEvents>,
    ctx: Arc<CoreCtx>,
    brief: PathBuf,
    launch: String,
    home: tempfile::TempDir,
}

fn world() -> World {
    let home = tempfile::tempdir().unwrap();
    let brief = brief_path(PANE, home.path());
    let launch = launch_line(
        &Harness::Claude,
        &ResumeLogin::default(),
        Some("/w"),
        &brief,
    )
    .unwrap();
    let inner = ScriptedPane::new(vec![&format!("➜ w {launch}\n{r}\n❯ \n{r}\n", r = rule())]);
    inner.set_foreground(claude_up());
    inner.when_sent(typed(&launch), claude_up());
    let pane = Arc::new(Writer {
        inner,
        brief: brief.clone(),
    });
    let events = Arc::new(RecordingEvents::default());
    let killed = pane.clone();
    let ctx = Arc::new(CoreCtx {
        clock: Arc::new(FakeClock::at(1_000_000.0)),
        events: events.clone(),
        home: home.path().to_path_buf(),
        accounts: AccountList::default(),
        kill: Arc::new(move |_| {
            killed.inner.set_foreground(PaneForeground::Shell);
            true
        }),
    });
    World {
        pane,
        events,
        ctx,
        brief,
        launch,
        home,
    }
}

/// The world on real time, for a handoff that must still be waiting when
/// the test looks (the fake clock runs out the 10 minutes at once).
fn real_time(w: &World) -> Arc<CoreCtx> {
    Arc::new(CoreCtx {
        clock: Arc::new(zetty_agent_core::seams::SystemClock),
        ..CoreCtx::clone(&w.ctx)
    })
}

fn facts() -> PaneFacts {
    PaneFacts {
        pane: PANE.into(),
        harness: Some(Harness::Claude),
        status: Some(AgentState::Idle),
        session: Some(AgentSessionRef {
            id: "old".into(),
            cwd: Some("/w".into()),
        }),
        spawned_account: None,
        running_account: None,
        cwd: Some("/w".into()),
    }
}

fn request(mode: HandoffMode) -> HandoffRequest {
    HandoffRequest {
        to: None,
        asking: false,
        force: false,
        mode,
    }
}

fn hand_off(w: &World, handoffs: &Handoffs, mode: HandoffMode) -> HandoffStart {
    let pane: Arc<dyn Pane> = w.pane.clone();
    handoffs.start(
        facts(),
        request(mode),
        pane,
        w.ctx.clone(),
        &Restarts::default(),
    )
}

fn until_finished(events: &RecordingEvents) -> Vec<Event> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        seen.extend(events.taken());
        if seen.iter().any(|e| matches!(e, Event::JobFinished { .. })) {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the handoff never finished: {seen:?}");
}

fn finished_back() -> Event {
    Event::JobFinished {
        pane: PANE.into(),
        job: JobKind::Handoff,
        finish: Finish::Back,
        message: None,
    }
}

#[test]
fn the_brief_folder_is_private() {
    let w = world();
    std::fs::create_dir_all(w.home.path().join(".zetty/transfers")).unwrap();
    std::fs::set_permissions(
        w.home.path().join(".zetty/transfers"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let mut req = request(HandoffMode::Relaunch);
    req.asking = true;
    let pane: Arc<dyn Pane> = w.pane.clone();
    Handoffs::default().start(facts(), req, pane, real_time(&w), &Restarts::default());
    let mode = std::fs::metadata(w.home.path().join(".zetty/transfers"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn asking_returns_the_write_prompt_and_types_nothing() {
    let w = world();
    let mut req = request(HandoffMode::Relaunch);
    req.asking = true;
    let pane: Arc<dyn Pane> = w.pane.clone();
    let handoffs = Handoffs::default();
    let got = handoffs.start(facts(), req, pane, real_time(&w), &Restarts::default());
    assert_eq!(got, HandoffStart::Asked(write_prompt(&w.brief)));
    assert!(w.pane.inner.sent().is_empty());
    assert!(handoffs.is_waiting(PANE));
    assert!(handoffs.cancel(PANE));
    assert!(!handoffs.is_waiting(PANE));
}

#[test]
fn a_brief_that_stops_growing_starts_the_new_session_on_it() {
    let w = world();
    let handoffs = Handoffs::default();
    assert_eq!(
        hand_off(&w, &handoffs, HandoffMode::Relaunch),
        HandoffStart::Started
    );
    let events = until_finished(&w.events);
    assert_eq!(
        events,
        vec![
            Event::JobStarted {
                pane: PANE.into(),
                job: JobKind::Handoff,
            },
            finished_back(),
        ]
    );
    let sent = w.pane.inner.sent();
    assert_eq!(sent.iter().filter(|s| **s == typed(&w.launch)).count(), 1);
    assert!(w.brief.exists(), "kept until the new session has read it");
}

#[test]
fn brief_only_quits_and_starts_nothing() {
    let w = world();
    let handoffs = Handoffs::default();
    assert_eq!(
        hand_off(&w, &handoffs, HandoffMode::BriefOnly),
        HandoffStart::Started
    );
    assert_eq!(until_finished(&w.events).pop(), Some(finished_back()));
    assert!(!w.pane.inner.sent().contains(&typed(&w.launch)));
    assert!(w.brief.exists());
    // No new session is told to read it, so nothing deletes it.
    handoffs.observe(PANE, &Harness::Claude, AgentState::Ended, Some("new"));
    assert!(w.brief.exists());
}

#[test]
fn the_brief_goes_after_the_new_sessions_first_turn() {
    let w = world();
    let handoffs = Handoffs::default();
    hand_off(&w, &handoffs, HandoffMode::Relaunch);
    until_finished(&w.events);
    handoffs.observe(PANE, &Harness::Claude, AgentState::Idle, Some("new"));
    handoffs.observe(PANE, &Harness::Claude, AgentState::Running, Some("new"));
    assert!(w.brief.exists());
    handoffs.observe(PANE, &Harness::Claude, AgentState::Idle, Some("new"));
    assert!(!w.brief.exists());
}

#[test]
fn an_event_from_the_old_session_is_ignored() {
    let w = world();
    let handoffs = Handoffs::default();
    hand_off(&w, &handoffs, HandoffMode::Relaunch);
    until_finished(&w.events);
    handoffs.observe(PANE, &Harness::Claude, AgentState::Ended, Some("old"));
    assert!(w.brief.exists());
    handoffs.observe(PANE, &Harness::Claude, AgentState::Ended, Some("new"));
    assert!(!w.brief.exists());
}

#[test]
fn a_second_handoff_is_refused_while_one_waits() {
    let w = world();
    let handoffs = Handoffs::default();
    let mut req = request(HandoffMode::Relaunch);
    req.asking = true;
    let pane: Arc<dyn Pane> = w.pane.clone();
    handoffs.start(
        facts(),
        req,
        pane.clone(),
        real_time(&w),
        &Restarts::default(),
    );
    assert_eq!(
        handoffs.start(
            facts(),
            request(HandoffMode::Relaunch),
            pane,
            real_time(&w),
            &Restarts::default()
        ),
        HandoffStart::Refused(
            "This pane is already being handed off; its agent is writing the brief.".into()
        )
    );
    handoffs.cancel(PANE);
}

#[test]
fn a_running_turn_is_declined_without_force() {
    let w = world();
    let mut f = facts();
    f.status = Some(AgentState::Running);
    let pane: Arc<dyn Pane> = w.pane.clone();
    let got = Handoffs::default().start(
        f,
        request(HandoffMode::Relaunch),
        pane,
        w.ctx.clone(),
        &Restarts::default(),
    );
    assert_eq!(got, HandoffStart::Declined);
    assert!(w.pane.inner.sent().is_empty());
}

#[test]
fn an_unknown_target_lists_the_choices() {
    let w = world();
    let mut req = request(HandoffMode::Relaunch);
    req.to = Some("nobody".into());
    let pane: Arc<dyn Pane> = w.pane.clone();
    let got = Handoffs::default().start(facts(), req, pane, w.ctx.clone(), &Restarts::default());
    assert_eq!(
        got,
        HandoffStart::Refused(
            "no account or agent named \"nobody\" — choose one of: claude, codex".into()
        )
    );
}

#[test]
fn a_pane_without_claude_or_codex_is_refused() {
    let w = world();
    let mut f = facts();
    f.harness = None;
    let pane: Arc<dyn Pane> = w.pane.clone();
    assert_eq!(
        Handoffs::default().start(
            f,
            request(HandoffMode::Relaunch),
            pane,
            w.ctx.clone(),
            &Restarts::default()
        ),
        HandoffStart::Refused("No Claude or Codex is running in this pane.".into())
    );
}

fn md(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, "brief").unwrap();
    p
}

#[test]
fn day_old_briefs_are_swept() {
    let dir = tempfile::tempdir().unwrap();
    let old = md(dir.path(), "A.md");
    let other = dir.path().join("keep.txt");
    std::fs::write(&other, "x").unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    sweep_stale_briefs(dir.path(), now + 60.0);
    assert!(old.exists(), "a minute old is kept");
    sweep_stale_briefs(dir.path(), now + STALE_AFTER + 60.0);
    assert!(!old.exists());
    assert!(other.exists(), "only briefs are swept");
}

#[test]
fn a_brief_never_written_leaves_the_agent_running() {
    let w = world();
    let quiet = ScriptedPane::new(vec![&format!("{r}\n❯ \n{r}\n", r = rule())]);
    quiet.set_foreground(claude_up());
    let pane: Arc<dyn Pane> = Arc::new(quiet);
    let handoffs = Handoffs::default();
    let got = handoffs.start(
        facts(),
        request(HandoffMode::Relaunch),
        pane,
        w.ctx.clone(),
        &Restarts::default(),
    );
    assert_eq!(got, HandoffStart::Started);
    assert_eq!(
        until_finished(&w.events),
        vec![Event::JobFinished {
            pane: PANE.into(),
            job: JobKind::Handoff,
            finish: Finish::DidNotQuit,
            message: Some(
                "Claude did not write its brief within 10 minutes, so it was left running.".into()
            ),
        }]
    );
    assert!(!handoffs.is_waiting(PANE));
}
