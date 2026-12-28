//! Hibernate with handoffs: each agent compacts its conversation first, and
//! the project is put away only once every one has (the app's
//! `captureHandoffRecords`, `HibernationPreparation`, `HandoffCompactor`,
//! `HibernationTeardown` and `stopCodexTerminals`). A failure leaves the
//! project awake, where it is seen while the conversation is still there.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zetty_model::agents::{AgentInfo, AgentState};
use zetty_model::handoff::{PaneResult, compaction_line, title};
use zetty_model::prompt_box::{CodexStopStep, codex_stop_step, keys};

use crate::accounts::AccountList;
use crate::compact::{Handoff, Timing, await_own, compact, handoff, transcript_end};
use crate::foreground::{PaneForeground, ProcessTable};
use crate::lines::{login_account_id, login_config_dir};
use crate::records::{HandoffRecord, RecordStore};
use crate::restart::PaneFacts;
use crate::seams::{Clock, CoreCtx, Pane};
use crate::transcripts::{find, latest_session, read_tail};

/// Past this an automatic hibernate asks for no handoff: the first pass
/// after an update would otherwise compact every stale conversation.
pub const HANDOFF_WITHIN: f64 = 7.0 * 86_400.0;
/// How long idle shells get to exit before what is left is killed.
pub const TEARDOWN_GRACE: f64 = 3.0;
/// Typed into an idle shell, the line cleared first.
pub const EXIT_INPUT: &[u8] = b"\x05\x15exit\r";
const TITLE_READ: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HibernateKind {
    /// Somebody asked.
    Manual,
    /// `hibernate-after`: it gives way to the project being looked at again.
    Automatic,
}

/// Whether a pane's agent, quiet for `quiet_for` seconds, gets a handoff.
pub fn writes_handoff(kind: HibernateKind, quiet_for: Option<f64>) -> bool {
    kind == HibernateKind::Manual || quiet_for.unwrap_or(0.0) <= HANDOFF_WITHIN
}

/// A project on its way to hibernating: every pane it had when asked, and
/// the agent panes still being waited on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preparation {
    pub panes: Vec<String>,
    pub awaiting: BTreeSet<String>,
    pub compacted: BTreeSet<String>,
}

impl Preparation {
    pub fn new(panes: Vec<String>, awaiting: BTreeSet<String>) -> Preparation {
        Preparation {
            panes,
            awaiting,
            compacted: BTreeSet::new(),
        }
    }

    /// Whether this pane's handoff is being written, or written and waiting
    /// on the others.
    pub fn is_writing(&self, pane: &str) -> bool {
        self.awaiting.contains(pane) || self.compacted.contains(pane)
    }

    /// One added or closed since was never examined, and ends the attempt.
    pub fn describes(&self, current: &[String]) -> bool {
        current.iter().collect::<BTreeSet<_>>() == self.panes.iter().collect()
    }

    /// A pane is done. `None` while others are out, or for a pane not
    /// waited on; `Ok` with the compacted panes once every one is; `Err`
    /// with the pane and why at the first failure.
    pub fn finish(
        &mut self,
        pane: &str,
        result: &PaneResult,
    ) -> Option<Result<BTreeSet<String>, (String, String)>> {
        if !self.awaiting.remove(pane) {
            return None;
        }
        match result {
            PaneResult::Failed(reason) => return Some(Err((pane.to_owned(), reason.clone()))),
            PaneResult::Compacted => {
                self.compacted.insert(pane.to_owned());
            }
            PaneResult::Skipped => {}
        }
        self.awaiting.is_empty().then(|| Ok(self.compacted.clone()))
    }
}

/// A pane of the project being hibernated, as the host sees it now.
pub struct HibernatePane {
    pub facts: PaneFacts,
    pub pane: Arc<dyn Pane>,
    /// The pane's title, for the list a waiting handoff is picked from.
    pub title: Option<String>,
    /// When its conversation last changed (seconds since 1970).
    pub last_activity: Option<f64>,
}

/// One record per pane holding an agent that can leave a handoff, taken
/// before anything is asked of the panes. Panes whose hooks named no
/// conversation get one from the harness's store, never one `claimed`
/// already: panes sharing a folder each get a different conversation.
pub fn capture_records(
    project: &str,
    panes: &[HibernatePane],
    kind: HibernateKind,
    now: f64,
    home: &Path,
    accounts: &AccountList,
    claimed: &mut BTreeSet<String>,
) -> Vec<HandoffRecord> {
    claimed.extend(
        panes
            .iter()
            .filter_map(|p| p.facts.session.as_ref().map(|s| s.id.clone())),
    );
    let mut records = Vec::new();
    for p in panes {
        let f = &p.facts;
        let Some(harness) = f.harness.clone().filter(|h| compaction_line(h).is_some()) else {
            continue;
        };
        let running = f.running_account.as_deref();
        let spawned = f.spawned_account.as_deref();
        let config = login_config_dir(&harness, running, spawned, accounts);
        let (session_id, cwd) = match &f.session {
            Some(s) => (s.id.clone(), s.cwd.clone().or_else(|| f.cwd.clone())),
            None => {
                let Some(cwd) = f.cwd.clone() else { continue };
                let Some(id) = latest_session(home, &harness, &cwd, config.as_deref(), claimed)
                else {
                    continue;
                };
                claimed.insert(id.clone());
                (id, Some(cwd))
            }
        };
        if !writes_handoff(kind, p.last_activity.map(|t| now - t)) {
            continue;
        }
        records.push(HandoffRecord {
            surface: f.pane.clone(),
            agent: harness.clone(),
            session_id,
            cwd,
            account_id: Some(login_account_id(&harness, running, spawned, accounts)),
            config,
            requested_at: now,
            project: Some(project.to_owned()),
            title: p.title.clone(),
            wake: None,
        });
    }
    records
}

/// Saves the records of the panes that compacted, and nothing else: the
/// project's other handoffs, waiting to be picked, outlive its put-away.
/// On a failure the ones saved are removed again; `Err` names the pane.
pub fn save_put_away(store: &RecordStore, compacted: &[HandoffRecord]) -> Result<(), String> {
    for r in compacted {
        if store.save(r).is_err() {
            for saved in compacted {
                store.remove(&saved.surface);
            }
            return Err(r.surface.clone());
        }
    }
    Ok(())
}

/// What the conversation is called, from its transcript.
fn transcript_title(home: &Path, agent: &AgentInfo) -> Option<String> {
    let path = find(home, agent)?;
    let tail = read_tail(&path, TITLE_READ).ok()?;
    title(&agent.harness, &tail)
}

type Deliver = Box<dyn FnOnce(PaneResult, Option<String>) + Send>;
/// A compaction: its result and the conversation's title after it.
type Work = Box<dyn FnOnce(&AtomicBool) -> (PaneResult, Option<String>) + Send>;

struct Slot {
    cancelled: Arc<AtomicBool>,
    deliver: Mutex<Option<Deliver>>,
}

/// The compactions in flight, across hibernate attempts: one still running
/// from an attempt that was called off is the one a new attempt waits on,
/// so a second is never typed (B4).
#[derive(Clone)]
pub struct Compactor {
    slots: Arc<Mutex<HashMap<String, Arc<Slot>>>>,
    timing: Timing,
}

impl Default for Compactor {
    fn default() -> Compactor {
        Compactor::with_timing(Timing::APP)
    }
}

impl Compactor {
    /// Compactions given `timing` (a host's tests shorten the app's).
    pub fn with_timing(timing: Timing) -> Compactor {
        Compactor {
            slots: Arc::default(),
            timing,
        }
    }

    pub fn is_active(&self, pane: &str) -> bool {
        self.slots.lock().unwrap().contains_key(pane)
    }

    /// Stops waiting on a pane: no key is typed after this (B3), and its
    /// answer, when it comes, is dropped.
    pub fn cancel(&self, pane: &str) {
        if let Some(slot) = self.slots.lock().unwrap().get(pane) {
            slot.cancelled.store(true, Ordering::SeqCst);
        }
    }

    fn run(&self, pane: &str, work: Work, deliver: Deliver) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get(pane) {
            // Called off moments ago and asked for again: it is still under
            // way, and its answer counts after all.
            slot.cancelled.store(false, Ordering::SeqCst);
            *slot.deliver.lock().unwrap() = Some(deliver);
            return;
        }
        let slot = Arc::new(Slot {
            cancelled: Arc::new(AtomicBool::new(false)),
            deliver: Mutex::new(Some(deliver)),
        });
        slots.insert(pane.to_owned(), slot.clone());
        drop(slots);
        let me = self.clone();
        let pane = pane.to_owned();
        std::thread::spawn(move || {
            let (result, title) = work(&slot.cancelled);
            me.slots.lock().unwrap().remove(&pane);
            let deliver = slot.deliver.lock().unwrap().take();
            if !slot.cancelled.load(Ordering::SeqCst)
                && let Some(deliver) = deliver
            {
                deliver(result, title);
            }
        });
    }
}

/// What the asking agent (`hibernate --self`) is told to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelfAnswer {
    /// Compact your own conversation: the hibernate waits on it.
    Compact,
    /// Nothing is needed of you (B5).
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RunOutcome {
    /// Every agent is done: put the project away, saving these records.
    PutAway {
        compacted: Vec<HandoffRecord>,
    },
    /// This pane could not hand off: the project stays awake.
    LeftAwake {
        pane: String,
        reason: String,
    },
    Cancelled,
}

struct RunState {
    prep: Preparation,
    records: HashMap<String, HandoffRecord>,
    done: Option<Box<dyn FnOnce(RunOutcome) + Send>>,
    failure: Option<(String, String)>,
}

/// One project's hibernate while its agents compact.
#[derive(Clone)]
pub struct HibernationRun {
    state: Arc<Mutex<RunState>>,
    compactor: Compactor,
}

impl HibernationRun {
    /// Plans each record (nothing to hand off, a handoff already, or to
    /// compact), starts the compactions, and answers the asking pane at
    /// once. `done` hears the outcome exactly once, from start itself when
    /// nothing needs waiting on.
    pub fn start(
        _project: &str,
        records: Vec<HandoffRecord>,
        panes: Vec<HibernatePane>,
        asker: Option<&str>,
        ctx: Arc<CoreCtx>,
        compactor: &Compactor,
        done: Box<dyn FnOnce(RunOutcome) + Send>,
    ) -> (HibernationRun, SelfAnswer) {
        let order: Vec<String> = panes.iter().map(|p| p.facts.pane.clone()).collect();
        let run = HibernationRun {
            state: Arc::new(Mutex::new(RunState {
                prep: Preparation::new(order, records.iter().map(|r| r.surface.clone()).collect()),
                records: records
                    .iter()
                    .map(|r| (r.surface.clone(), r.clone()))
                    .collect(),
                done: Some(done),
                failure: None,
            })),
            compactor: compactor.clone(),
        };
        let by_id: HashMap<&str, &HibernatePane> =
            panes.iter().map(|p| (p.facts.pane.as_str(), p)).collect();
        let mut answer = SelfAnswer::None;
        let mut now_done = Vec::new();
        let mut jobs = Vec::new();
        for r in &records {
            let agent = r.agent_info();
            let Some(p) = by_id.get(r.surface.as_str()) else {
                now_done.push((
                    r.surface.clone(),
                    PaneResult::Failed("its pane is gone".into()),
                    None,
                ));
                continue;
            };
            match handoff(&ctx.home, &agent) {
                Handoff::Nothing => now_done.push((r.surface.clone(), PaneResult::Skipped, None)),
                Handoff::Ready => {
                    let t = transcript_title(&ctx.home, &agent);
                    now_done.push((r.surface.clone(), PaneResult::Compacted, t));
                }
                Handoff::Needed => {
                    let own = asker == Some(r.surface.as_str());
                    if own {
                        answer = SelfAnswer::Compact;
                    }
                    // Its end before it is told to compact, so its own
                    // compaction is read from there.
                    let from = own.then(|| transcript_end(&ctx.home, &agent));
                    let mid_turn = p.facts.status == Some(AgentState::Running);
                    jobs.push((r.surface.clone(), agent, p.pane.clone(), from, mid_turn));
                }
            }
        }
        for (pane, agent, handle, from, mid_turn) in jobs {
            let home = ctx.home.clone();
            let t = compactor.timing;
            let work = Box::new(move |cancelled: &AtomicBool| {
                let result = match from {
                    Some(from) => await_own(&home, &agent, from, &t, cancelled),
                    None => compact(handle.as_ref(), &home, &agent, mid_turn, &t, cancelled),
                };
                // Read after compacting: a harness may retitle as it summarises.
                (result, transcript_title(&home, &agent))
            });
            let me = run.clone();
            let id = pane.clone();
            compactor.run(
                &pane,
                work,
                Box::new(move |result, title| me.finish(&id, result, title)),
            );
        }
        for (pane, result, t) in now_done {
            run.finish(&pane, result, t);
        }
        if records.is_empty() {
            // Nothing to wait on: no pane will finish to say so.
            let done = run.state.lock().unwrap().done.take();
            if let Some(done) = done {
                done(RunOutcome::PutAway {
                    compacted: Vec::new(),
                });
            }
        }
        (run, answer)
    }

    fn finish(&self, pane: &str, result: PaneResult, t: Option<String>) {
        let mut s = self.state.lock().unwrap();
        if s.done.is_none() {
            return;
        }
        // The conversation's own title over the pane's (B10).
        if let (Some(t), Some(r)) = (t, s.records.get_mut(pane)) {
            r.title = Some(t);
        }
        let outcome = match s.prep.finish(pane, &result) {
            None => return,
            Some(Err((pane, reason))) => {
                s.failure = Some((pane.clone(), reason.clone()));
                for other in &s.prep.awaiting {
                    self.compactor.cancel(other);
                }
                RunOutcome::LeftAwake { pane, reason }
            }
            Some(Ok(compacted)) => RunOutcome::PutAway {
                compacted: s
                    .prep
                    .panes
                    .iter()
                    .filter(|p| compacted.contains(*p))
                    .filter_map(|p| s.records.get(p).cloned())
                    .collect(),
            },
        };
        let done = s.done.take();
        drop(s);
        if let Some(done) = done {
            done(outcome);
        }
    }

    /// Calls the attempt off. The project was never put away; a
    /// conversation that compacted already stays compacted.
    pub fn cancel(&self, _why: &str) {
        let mut s = self.state.lock().unwrap();
        let Some(done) = s.done.take() else {
            return;
        };
        for pane in &s.prep.awaiting {
            self.compactor.cancel(pane);
        }
        drop(s);
        done(RunOutcome::Cancelled);
    }

    /// The panes whose handoff is being written, while the attempt runs.
    pub fn writing(&self) -> Vec<String> {
        let s = self.state.lock().unwrap();
        if s.done.is_none() {
            return Vec::new();
        }
        s.prep
            .panes
            .iter()
            .filter(|p| s.prep.is_writing(p))
            .cloned()
            .collect()
    }

    /// The pane that could not hand off, and why.
    pub fn failure(&self) -> Option<(String, String)> {
        self.state.lock().unwrap().failure.clone()
    }
}

/// How a project's sessions are ended: a shell at its prompt is asked to
/// `exit`, so it leaves the way a person would; whatever is alive after
/// `TEARDOWN_GRACE` is killed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TeardownPlan {
    /// Panes at a bare shell prompt: sent `EXIT_INPUT` first.
    pub exit: Vec<String>,
    /// Every pane of the project, in order.
    pub all: Vec<String>,
}

impl TeardownPlan {
    /// True once no exiting pane is still listed; busy ones do not hold the
    /// wait up, they are killed regardless.
    pub fn exits_finished(&self, listed: &BTreeSet<String>) -> bool {
        !self.exit.iter().any(|p| listed.contains(p))
    }

    /// What is still alive, i.e. what to kill.
    pub fn remaining(&self, listed: &BTreeSet<String>) -> Vec<String> {
        self.all
            .iter()
            .filter(|p| listed.contains(*p))
            .cloned()
            .collect()
    }
}

/// `exit` goes only into a shell known to be in front, whose agent is not
/// running or waiting on the person: an unreadable pane could be an editor
/// or an agent's prompt.
pub fn teardown_plan(fronts: &[(String, PaneForeground, Option<AgentState>)]) -> TeardownPlan {
    TeardownPlan {
        exit: fronts
            .iter()
            .filter(|(_, f, s)| {
                *f == PaneForeground::Shell
                    && !matches!(s, Some(AgentState::Running | AgentState::NeedsAttention))
            })
            .map(|(p, _, _)| p.clone())
            .collect(),
        all: fronts.iter().map(|(p, _, _)| p.clone()).collect(),
    }
}

/// The panes (with their shell's pid) that have Codex in front, read off a
/// process table taken now: a closed pane carries no reading of its own.
pub fn codex_panes(panes: &[(String, i32)], table: &ProcessTable) -> Vec<String> {
    panes
        .iter()
        .filter(|(_, pid)| table.command(*pid).as_deref() == Some("codex"))
        .map(|(p, _)| p.clone())
        .collect()
}

const INTERRUPT_SETTLE: Duration = Duration::from_millis(1500);
const ENTER_DELAY: Duration = Duration::from_millis(300);

/// Has a Codex pane stop what it has running before its session ends: its
/// commands run under its shared daemon, which killing the session does not
/// reach. Escape (kitty, then bare) for a running turn, then `/stop` with
/// its Enter in a write of its own. False when the screen could not be
/// read or a key not sent.
pub fn stop_codex_terminals(pane: &dyn Pane, clock: &dyn Clock) -> bool {
    let mut escapes = vec![keys::ESCAPE, keys::BARE_ESCAPE].into_iter();
    // At most: interrupt, interrupt the other way, stop.
    for _ in 0..3 {
        let Ok(screen) = pane.screen() else {
            return false;
        };
        match codex_stop_step(&screen) {
            CodexStopStep::Nothing => return true,
            CodexStopStep::Interrupt => {
                let Some(key) = escapes.next() else {
                    return false;
                };
                if pane.send(key).is_err() {
                    return false;
                }
                clock.sleep(INTERRUPT_SETTLE);
            }
            CodexStopStep::Stop => {
                if pane.send(b"/stop").is_err() {
                    return false;
                }
                clock.sleep(ENTER_DELAY);
                let sent = pane.send(b"\r").is_ok();
                clock.sleep(INTERRUPT_SETTLE);
                return sent;
            }
        }
    }
    true
}
