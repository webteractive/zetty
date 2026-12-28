//! Hibernate with handoffs: which panes get records, the run that waits
//! for every agent to compact, and how the sessions are ended (the app's
//! `HandoffPolicy`, `HibernationPreparation`, `HibernationTeardown`,
//! `HandoffCompactor` and `captureHandoffRecords`).

use std::collections::BTreeSet;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zetty_agent_core::accounts::AccountList;
use zetty_agent_core::compact::{Handoff, handoff};
use zetty_agent_core::foreground::{PaneForeground, ProcessTable};
use zetty_agent_core::hibernate::{
    Compactor, EXIT_INPUT, HibernateKind, HibernatePane, HibernationRun, Preparation, RunOutcome,
    SelfAnswer, TEARDOWN_GRACE, capture_records, codex_panes, save_put_away, stop_codex_terminals,
    teardown_plan, writes_handoff,
};
use zetty_agent_core::records::{HandoffRecord, RecordStore};
use zetty_agent_core::restart::{AgentSessionRef, PaneFacts};
use zetty_agent_core::seams::{CoreCtx, Pane};
use zetty_agent_core::testing::{FakeClock, RecordingEvents, ScriptedPane};
use zetty_model::agents::{AgentInfo, AgentState, Harness};
use zetty_model::handoff::PaneResult;

// The policy.

#[test]
fn an_agent_quiet_for_over_a_week_gets_no_handoff_on_an_automatic_hibernate() {
    let week = 7.0 * 86_400.0;
    assert!(writes_handoff(HibernateKind::Automatic, Some(week)));
    assert!(!writes_handoff(HibernateKind::Automatic, Some(week + 1.0)));
    assert!(writes_handoff(HibernateKind::Manual, Some(week * 10.0)));
    assert!(writes_handoff(HibernateKind::Automatic, None));
}

// The preparation.

fn prep() -> Preparation {
    Preparation::new(
        vec!["claude".into(), "codex".into(), "shell".into()],
        BTreeSet::from(["claude".to_owned(), "codex".to_owned()]),
    )
}

#[test]
fn a_project_is_put_away_only_once_every_agent_has_compacted() {
    let mut p = prep();
    assert_eq!(p.finish("claude", &PaneResult::Compacted), None);
    assert!(p.is_writing("claude"), "done, and waiting on the other");
    assert_eq!(
        p.finish("codex", &PaneResult::Compacted),
        Some(Ok(BTreeSet::from([
            "claude".to_owned(),
            "codex".to_owned()
        ])))
    );
}

#[test]
fn one_failure_leaves_the_project_awake() {
    let mut p = prep();
    assert_eq!(
        p.finish(
            "claude",
            &PaneResult::Failed("its prompt box holds a draft".into())
        ),
        Some(Err((
            "claude".to_owned(),
            "its prompt box holds a draft".to_owned()
        )))
    );
}

#[test]
fn a_pane_not_waited_on_changes_nothing() {
    let mut p = prep();
    assert_eq!(p.finish("shell", &PaneResult::Compacted), None);
    assert!(!p.is_writing("shell"));
    p.finish("claude", &PaneResult::Compacted);
    assert_eq!(p.finish("claude", &PaneResult::Failed("late".into())), None);
}

#[test]
fn panes_with_nothing_to_hand_off_are_no_failure() {
    let mut p = prep();
    assert_eq!(p.finish("codex", &PaneResult::Skipped), None);
    assert_eq!(
        p.finish("claude", &PaneResult::Compacted),
        Some(Ok(BTreeSet::from(["claude".to_owned()])))
    );
    let mut nothing = prep();
    nothing.finish("claude", &PaneResult::Skipped);
    assert_eq!(
        nothing.finish("codex", &PaneResult::Skipped),
        Some(Ok(BTreeSet::new()))
    );
}

#[test]
fn a_pane_added_or_closed_since_ends_the_attempt() {
    let p = prep();
    let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(p.describes(&s(&["shell", "codex", "claude"])));
    assert!(!p.describes(&s(&["claude", "codex"])));
    assert!(!p.describes(&s(&["claude", "codex", "shell", "new"])));
}

// The teardown.

fn front(
    id: &str,
    f: PaneForeground,
    s: Option<AgentState>,
) -> (String, PaneForeground, Option<AgentState>) {
    (id.into(), f, s)
}

fn claude_up() -> PaneForeground {
    PaneForeground::Tool {
        name: "claude".into(),
        pid: 4242,
    }
}

#[test]
fn only_a_bare_shell_is_asked_to_exit() {
    let plan = teardown_plan(&[
        front("shell", PaneForeground::Shell, None),
        front("agent", claude_up(), Some(AgentState::Idle)),
    ]);
    assert_eq!(plan.exit, vec!["shell"]);
    assert_eq!(plan.all, vec!["shell", "agent"]);
}

#[test]
fn a_pane_that_could_not_be_read_is_not_typed_into() {
    let plan = teardown_plan(&[front("unprobed", PaneForeground::Unknown, None)]);
    assert!(plan.exit.is_empty());
    assert_eq!(plan.all, vec!["unprobed"]);
}

#[test]
fn a_busy_agent_is_not_typed_into_even_if_a_shell_is_in_front() {
    for s in [AgentState::Running, AgentState::NeedsAttention] {
        let plan = teardown_plan(&[front("stale", PaneForeground::Shell, Some(s))]);
        assert!(plan.exit.is_empty());
    }
}

#[test]
fn exits_are_finished_once_no_exiting_pane_is_listed() {
    let plan = teardown_plan(&[
        front("shell", PaneForeground::Shell, None),
        front(
            "agent",
            PaneForeground::Tool {
                name: "vim".into(),
                pid: 1,
            },
            None,
        ),
    ]);
    let listed = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    assert!(plan.exits_finished(&listed(&["agent"])));
    assert!(!plan.exits_finished(&listed(&["shell", "agent"])));
    assert_eq!(plan.remaining(&listed(&["agent", "zzz"])), vec!["agent"]);
    assert!(plan.remaining(&listed(&[])).is_empty());
}

#[test]
fn exit_input_clears_the_prompt_line_first() {
    assert_eq!(EXIT_INPUT, b"\x05\x15exit\r");
    assert_eq!(TEARDOWN_GRACE, 3.0);
}

#[test]
fn codex_panes_are_found_in_the_process_table_itself() {
    let ps = "\
500 1 500 Ss ttys001 0:00.10 700 -zsh
501 500 501 S+ ttys001 0:01.00 9000 codex Run the tests
600 1 600 Ss ttys002 0:00.10 700 -zsh
601 600 601 S+ ttys002 0:01.00 9000 claude
700 1 700 Ss+ ttys003 0:00.10 700 -zsh";
    let table = ProcessTable::parse(ps);
    let panes = vec![
        ("a".to_owned(), 500),
        ("b".to_owned(), 600),
        ("c".to_owned(), 700),
        ("gone".to_owned(), 999),
    ];
    assert_eq!(codex_panes(&panes, &table), vec!["a"]);
    assert!(codex_panes(&[], &table).is_empty());
}

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/../../../Tests/ZettyCoreTests/Fixtures/promptbox/{name}.vt",
        env!("CARGO_MANIFEST_DIR")
    );
    String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned()
}

// Codex runs its commands under a shared daemon: ending its pane does not
// end them, so it is told to stop first.
#[test]
fn codex_terminals_are_stopped_with_slash_stop() {
    let pane = ScriptedPane::new(vec![&fixture("codex-background"), &fixture("codex-empty")]);
    let clock = FakeClock::at(0.0);
    assert!(stop_codex_terminals(&pane, &clock));
    assert_eq!(pane.sent(), vec![b"/stop".to_vec(), b"\r".to_vec()]);
}

#[test]
fn a_codex_with_nothing_running_is_left_alone() {
    let pane = ScriptedPane::new(vec![&fixture("codex-empty")]);
    assert!(stop_codex_terminals(&pane, &FakeClock::at(0.0)));
    assert!(pane.sent().is_empty());
}

// The records.

const CHAT: &str = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n\
{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[]}}\n";
const COMPACTED: &str = "{\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n";

fn transcript(home: &Path, cwd: &str, id: &str, body: &str) {
    let slug: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let dir = home.join(".claude/projects").join(slug);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{id}.jsonl")),
        format!("{{\"cwd\":\"{cwd}\"}}\n{body}"),
    )
    .unwrap();
}

fn facts(pane: &str, session: Option<&str>) -> PaneFacts {
    PaneFacts {
        pane: pane.into(),
        harness: Some(Harness::Claude),
        status: Some(AgentState::Idle),
        session: session.map(|id| AgentSessionRef {
            id: id.into(),
            cwd: Some("/w".into()),
        }),
        spawned_account: None,
        running_account: None,
        cwd: Some("/w".into()),
    }
}

fn hp(facts: PaneFacts, pane: Arc<dyn Pane>, last: Option<f64>) -> HibernatePane {
    HibernatePane {
        facts,
        pane,
        title: Some("✳ Fix it".into()),
        last_activity: last,
    }
}

fn shell_pane() -> Arc<dyn Pane> {
    Arc::new(ScriptedPane::new(vec!["$ "]))
}

const NOW: f64 = 2_000_000_000.0;

#[test]
fn an_automatic_hibernate_skips_an_agent_quiet_for_a_week() {
    let home = tempfile::tempdir().unwrap();
    let panes = vec![
        hp(
            facts("A", Some("11111111-aaaa")),
            shell_pane(),
            Some(NOW - 8.0 * 86_400.0),
        ),
        hp(
            facts("B", Some("22222222-bbbb")),
            shell_pane(),
            Some(NOW - 60.0),
        ),
    ];
    let mut claimed = BTreeSet::new();
    let auto = capture_records(
        "P",
        &panes,
        HibernateKind::Automatic,
        NOW,
        home.path(),
        &AccountList::default(),
        &mut claimed,
    );
    assert_eq!(
        auto.iter().map(|r| r.surface.as_str()).collect::<Vec<_>>(),
        vec!["B"]
    );
    let manual = capture_records(
        "P",
        &panes,
        HibernateKind::Manual,
        NOW,
        home.path(),
        &AccountList::default(),
        &mut BTreeSet::new(),
    );
    assert_eq!(manual.len(), 2);
    let b = &auto[0];
    assert_eq!(b.session_id, "22222222-bbbb");
    assert_eq!(b.project.as_deref(), Some("P"));
    assert_eq!(b.cwd.as_deref(), Some("/w"));
    assert_eq!(b.account_id.as_deref(), Some("@default"));
    assert_eq!(b.requested_at, NOW);
    assert_eq!(b.title.as_deref(), Some("✳ Fix it"));
}

// Panes sharing a folder whose hooks named nothing are each handed a
// different conversation, never the same one twice.
#[test]
fn panes_sharing_a_folder_get_different_conversations() {
    let home = tempfile::tempdir().unwrap();
    transcript(home.path(), "/w", "aaaaaaaa-0001", CHAT);
    std::thread::sleep(Duration::from_millis(20));
    transcript(home.path(), "/w", "aaaaaaaa-0002", CHAT);
    let panes = vec![
        hp(facts("A", None), shell_pane(), None),
        hp(facts("B", None), shell_pane(), None),
        hp(facts("C", Some("aaaaaaaa-0002")), shell_pane(), None),
    ];
    let records = capture_records(
        "P",
        &panes,
        HibernateKind::Manual,
        NOW,
        home.path(),
        &AccountList::default(),
        &mut BTreeSet::new(),
    );
    let ids: Vec<_> = records
        .iter()
        .map(|r| (r.surface.as_str(), r.session_id.as_str()))
        .collect();
    // C's hooks claimed the newest; A gets the other; B nothing.
    assert_eq!(ids, vec![("A", "aaaaaaaa-0001"), ("C", "aaaaaaaa-0002")]);
}

#[test]
fn a_pane_without_an_agent_leaves_no_record() {
    let home = tempfile::tempdir().unwrap();
    let mut f = facts("A", Some("11111111-aaaa"));
    f.harness = None;
    let records = capture_records(
        "P",
        &[hp(f, shell_pane(), None)],
        HibernateKind::Manual,
        NOW,
        home.path(),
        &AccountList::default(),
        &mut BTreeSet::new(),
    );
    assert!(records.is_empty());
}

// A transcript that cannot be read at all shows no reply, so the pane is
// skipped, as the app's `hasReply` check does. (B6, a readable head with an
// unreadable tail, needs compaction: `compact::handoff`'s `_ => Needed`.)
#[test]
fn an_unreadable_transcript_is_nothing_to_hand_off() {
    let home = tempfile::tempdir().unwrap();
    transcript(home.path(), "/w", "aaaaaaaa-0001", CHAT);
    let file = home.path().join(".claude/projects/-w/aaaaaaaa-0001.jsonl");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let agent = AgentInfo {
        harness: Harness::Claude,
        session: "aaaaaaaa-0001".into(),
        cwd: Some("/w".into()),
        config: None,
    };
    assert_eq!(handoff(home.path(), &agent), Handoff::Nothing);
}

// B8: a project's other handoffs, waiting to be picked, outlive its put-away.
#[test]
fn put_away_keeps_other_panes_waiting_records() {
    let dir = tempfile::tempdir().unwrap();
    let store = RecordStore {
        dir: dir.path().to_path_buf(),
    };
    let waiting = record("GONE", "P");
    store.save(&waiting).unwrap();
    save_put_away(&store, &[record("A", "P")]).unwrap();
    let all: BTreeSet<_> = store.all().into_iter().map(|r| r.surface).collect();
    assert_eq!(all, BTreeSet::from(["A".to_owned(), "GONE".to_owned()]));
}

fn record(surface: &str, project: &str) -> HandoffRecord {
    HandoffRecord {
        surface: surface.into(),
        agent: Harness::Claude,
        session_id: format!("{}-0001", surface.to_lowercase()),
        cwd: Some("/w".into()),
        account_id: None,
        config: None,
        requested_at: NOW,
        project: Some(project.into()),
        title: None,
        wake: None,
    }
}

// The run.

struct Outcomes(Mutex<Vec<RunOutcome>>);

impl Outcomes {
    fn new() -> Arc<Outcomes> {
        Arc::new(Outcomes(Mutex::new(Vec::new())))
    }
    fn sink(self: &Arc<Self>) -> Box<dyn FnOnce(RunOutcome) + Send> {
        let me = self.clone();
        Box::new(move |o| me.0.lock().unwrap().push(o))
    }
    fn wait(&self) -> Vec<RunOutcome> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if !self.0.lock().unwrap().is_empty() {
                std::thread::sleep(Duration::from_millis(50));
                return self.0.lock().unwrap().clone();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the run never ended");
    }
}

fn ctx(home: &Path) -> Arc<CoreCtx> {
    Arc::new(CoreCtx {
        clock: Arc::new(FakeClock::at(NOW)),
        events: Arc::new(RecordingEvents::default()),
        home: home.to_path_buf(),
        accounts: AccountList::default(),
        kill: Arc::new(|_| true),
    })
}

#[test]
fn a_project_whose_agents_compacted_already_is_put_away_at_once() {
    let home = tempfile::tempdir().unwrap();
    transcript(
        home.path(),
        "/w",
        "a-0001",
        &format!("{CHAT}{COMPACTED}{{\"type\":\"ai-title\",\"aiTitle\":\"The importer\"}}\n"),
    );
    let out = Outcomes::new();
    let (run, answer) = HibernationRun::start(
        "P",
        vec![record("A", "P")],
        vec![hp(facts("A", Some("a-0001")), shell_pane(), None)],
        None,
        ctx(home.path()),
        &Compactor::default(),
        out.sink(),
    );
    assert_eq!(answer, SelfAnswer::None);
    match out.wait().as_slice() {
        [RunOutcome::PutAway { compacted }] => {
            assert_eq!(compacted.len(), 1);
            // The conversation's own title over the pane's (B10).
            assert_eq!(compacted[0].title.as_deref(), Some("The importer"));
        }
        other => panic!("{other:?}"),
    }
    assert!(run.writing().is_empty());
}

#[test]
fn an_empty_conversation_is_skipped_not_failed() {
    let home = tempfile::tempdir().unwrap();
    let out = Outcomes::new();
    HibernationRun::start(
        "P",
        vec![record("A", "P")],
        vec![hp(facts("A", Some("a-0001")), shell_pane(), None)],
        None,
        ctx(home.path()),
        &Compactor::default(),
        out.sink(),
    );
    assert!(
        matches!(out.wait().as_slice(), [RunOutcome::PutAway { compacted }] if compacted.is_empty())
    );
}

/// A pane whose every screen read takes a while, counting the reads.
struct Slow {
    reads: AtomicUsize,
    screen: Option<String>,
    sent: Mutex<Vec<Vec<u8>>>,
}

impl Slow {
    fn new(screen: Option<&str>) -> Arc<Slow> {
        Arc::new(Slow {
            reads: AtomicUsize::new(0),
            screen: screen.map(str::to_owned),
            sent: Mutex::new(Vec::new()),
        })
    }
}

impl Pane for Slow {
    fn screen(&self) -> io::Result<String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(400));
        self.screen
            .clone()
            .ok_or_else(|| io::Error::other("unreadable"))
    }
    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        self.sent.lock().unwrap().push(bytes.to_vec());
        Ok(())
    }
    fn foreground(&self) -> PaneForeground {
        claude_up()
    }
    fn detached_work(&self) -> bool {
        false
    }
}

fn rule() -> String {
    "─".repeat(40)
}

// B3: once called off, nothing more is typed into the pane.
#[test]
fn no_key_is_sent_after_a_cancel() {
    let home = tempfile::tempdir().unwrap();
    transcript(home.path(), "/w", "a-0001", CHAT);
    let slow = Slow::new(Some(&format!("{r}\n❯ \n{r}\n", r = rule())));
    let out = Outcomes::new();
    let compactor = Compactor::default();
    let (run, _) = HibernationRun::start(
        "P",
        vec![record("A", "P")],
        vec![hp(facts("A", Some("a-0001")), slow.clone(), None)],
        None,
        ctx(home.path()),
        &compactor,
        out.sink(),
    );
    std::thread::sleep(Duration::from_millis(50));
    run.cancel("the project was woken");
    assert!(matches!(out.wait().as_slice(), [RunOutcome::Cancelled]));
    let deadline = Instant::now() + Duration::from_secs(5);
    while compactor.is_active("A") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!compactor.is_active("A"));
    assert!(slow.sent.lock().unwrap().is_empty());
}

// B4: a compaction still running from a cancelled attempt is the one a new
// attempt waits on; a second is never typed.
#[test]
fn a_compaction_still_running_is_reused() {
    let home = tempfile::tempdir().unwrap();
    transcript(home.path(), "/w", "a-0001", CHAT);
    let slow = Slow::new(None);
    let compactor = Compactor::default();
    let first = Outcomes::new();
    let (run, _) = HibernationRun::start(
        "P",
        vec![record("A", "P")],
        vec![hp(facts("A", Some("a-0001")), slow.clone(), None)],
        None,
        ctx(home.path()),
        &compactor,
        first.sink(),
    );
    std::thread::sleep(Duration::from_millis(50));
    run.cancel("again");
    let second = Outcomes::new();
    HibernationRun::start(
        "P",
        vec![record("A", "P")],
        vec![hp(facts("A", Some("a-0001")), slow.clone(), None)],
        None,
        ctx(home.path()),
        &compactor,
        second.sink(),
    );
    match second.wait().as_slice() {
        [RunOutcome::LeftAwake { pane, reason }] => {
            assert_eq!(pane, "A");
            assert_eq!(reason, "its screen could not be read");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        slow.reads.load(Ordering::SeqCst),
        1,
        "one compaction, not two"
    );
}

// B5: the asking agent is told to compact only when its conversation needs it.
#[test]
fn the_asker_is_told_none_when_nothing_needs_compacting() {
    let home = tempfile::tempdir().unwrap();
    transcript(home.path(), "/w", "a-0001", &format!("{CHAT}{COMPACTED}"));
    let out = Outcomes::new();
    let (_, answer) = HibernationRun::start(
        "P",
        vec![record("A", "P")],
        vec![hp(facts("A", Some("a-0001")), shell_pane(), None)],
        Some("A"),
        ctx(home.path()),
        &Compactor::default(),
        out.sink(),
    );
    assert_eq!(answer, SelfAnswer::None);
    out.wait();
}

#[test]
fn the_asker_is_told_to_compact_and_nothing_is_typed_into_it() {
    let home = tempfile::tempdir().unwrap();
    transcript(home.path(), "/w", "a-0001", CHAT);
    let slow = Slow::new(None);
    let out = Outcomes::new();
    let (run, answer) = HibernationRun::start(
        "P",
        vec![record("A", "P")],
        vec![hp(facts("A", Some("a-0001")), slow.clone(), None)],
        Some("A"),
        ctx(home.path()),
        &Compactor::default(),
        out.sink(),
    );
    assert_eq!(answer, SelfAnswer::Compact);
    assert_eq!(run.writing(), vec!["A"]);
    // It compacts: its transcript gains the marker.
    let file = home.path().join(".claude/projects/-w/a-0001.jsonl");
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap();
        f.write_all(COMPACTED.as_bytes()).unwrap();
    }
    let got = out.wait();
    assert!(
        matches!(got.as_slice(), [RunOutcome::PutAway { compacted }] if compacted.len() == 1),
        "{got:?}"
    );
    assert_eq!(
        slow.reads.load(Ordering::SeqCst),
        0,
        "its screen is never read"
    );
    assert!(slow.sent.lock().unwrap().is_empty());
}

// A project with no agent to hand off (or `--no-handoff`) is put away at
// once: its run has nothing to wait on.
#[test]
fn a_run_with_no_records_puts_away_at_once() {
    let home = tempfile::tempdir().unwrap();
    let out = Outcomes::new();
    HibernationRun::start(
        "P",
        Vec::new(),
        vec![hp(facts("A", None), shell_pane(), None)],
        None,
        ctx(home.path()),
        &Compactor::default(),
        out.sink(),
    );
    assert!(
        matches!(out.wait().as_slice(), [RunOutcome::PutAway { compacted }] if compacted.is_empty())
    );
}
