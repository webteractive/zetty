//! `Hibernate` with handoffs: every agent pane of the project compacts its
//! conversation first, and the project is put away only when all have; one
//! failure leaves it awake. The client is answered at once. Nothing reaches
//! disk before the put-away, so a cancelled attempt (or a server restarted
//! during one) leaves the project as it was
//! (`.hydra/rules/hibernation-handoffs.md`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc;
use zetty_model::agents::{AgentInfo, AgentState};
use zetty_model::handoff::{
    HandoffRecord, Outcome, PaneResult, Preparation, compaction_line, title,
};
use zetty_model::{Edit, Id, Pane, Workspace};
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;
use zetty_agent_core::compact::{self, Handoff, Timing};
use zetty_agent_core::transcripts;

use crate::holder_pane::HolderPane;
use crate::{durable, sessions};

/// Shortened timings for tests (`ZETTY_HANDOFF_TIMING=test`, debug builds
/// only: a release server always gives an agent the app's time).
#[cfg(debug_assertions)]
const TEST_TIMING: Timing = Timing {
    deadline: Duration::from_secs(20),
    poll: Duration::from_millis(100),
    screen: Duration::from_millis(300),
    resting_reads: 3,
    settle: Duration::from_millis(200),
    enter_delay: Duration::from_millis(100),
};

/// How long the asking pane's answer gets before its project is put away.
const OWN_ANSWER_GRACE: Duration = Duration::from_millis(500);

struct Running {
    prep: Preparation,
    cancelled: Arc<AtomicBool>,
}

/// The hibernates in progress, and the last failure of each project.
pub struct Hibernations {
    running: Mutex<HashMap<Id, Running>>,
    /// Panes whose compaction job is still going, perhaps for an attempt
    /// already called off.
    live: Arc<Mutex<HashSet<Id>>>,
    failures: Mutex<HashMap<Id, (Id, String)>>,
    timing: Timing,
}

impl Default for Hibernations {
    fn default() -> Hibernations {
        Hibernations {
            running: Mutex::new(HashMap::new()),
            live: Arc::default(),
            failures: Mutex::new(HashMap::new()),
            timing: timing(),
        }
    }
}

#[cfg(debug_assertions)]
fn timing() -> Timing {
    match std::env::var("ZETTY_HANDOFF_TIMING").as_deref() {
        Ok("test") => TEST_TIMING,
        _ => Timing::APP,
    }
}

#[cfg(not(debug_assertions))]
fn timing() -> Timing {
    Timing::APP
}

impl Hibernations {
    /// Whether the pane's handoff is being written now.
    pub fn writing(&self, pane: Id) -> bool {
        lock(&self.running)
            .values()
            .any(|r| r.prep.is_writing(pane))
    }

    /// The pane whose handoff failed last, and why.
    pub fn failure(&self, pane: Id) -> Option<String> {
        lock(&self.failures)
            .values()
            .find(|(p, _)| *p == pane)
            .map(|(_, reason)| reason.clone())
    }

    pub fn preparing(&self, project: Id) -> bool {
        lock(&self.running).contains_key(&project)
    }

    /// Stops waiting: the project stays awake. A compaction already typed
    /// finishes on its own and is not counted.
    pub fn cancel(&self, project: Id) -> bool {
        match lock(&self.running).remove(&project) {
            Some(r) => {
                r.cancelled.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

pub fn records_dir(state_root: &Path) -> PathBuf {
    state_root.join("handoffs")
}

fn record_path(dir: &Path, pane: Id) -> PathBuf {
    dir.join(format!("{pane}.json"))
}

pub fn save(dir: &Path, record: &HandoffRecord) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    let bytes = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
    durable::write(&record_path(dir, record.pane), &bytes)
}

pub fn load(dir: &Path, pane: Id) -> Option<HandoffRecord> {
    let bytes = std::fs::read(record_path(dir, pane)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The pane's record, only when it is of the conversation the pane keeps:
/// one left by a crash, or of a conversation since replaced, is no handoff.
pub fn load_for(dir: &Path, pane: &Pane) -> Option<HandoffRecord> {
    let record = load(dir, pane.id)?;
    let agent = pane.agent.as_ref()?;
    (record.pane == pane.id
        && record.agent.harness == agent.harness
        && record.agent.session == agent.session)
        .then_some(record)
}

pub fn remove(dir: &Path, pane: Id) {
    let path = record_path(dir, pane);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("json.bak"));
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_default()
}

fn home() -> PathBuf {
    PathBuf::from(sessions::home())
}

/// An agent pane that can hand off: its id, its session and its agent.
type AgentPane = (Id, String, AgentInfo);

/// The project's panes, and those whose agent can hand off.
fn panes_of(ws: &Workspace, project: Id) -> Option<(BTreeSet<Id>, Vec<AgentPane>)> {
    let p = ws.projects.iter().find(|p| p.id == project)?;
    let mut all = BTreeSet::new();
    let mut agents = Vec::new();
    for pane in p.tabs.iter().flat_map(|t| t.root.panes()) {
        all.insert(pane.id);
        // A pane in zmx or the app has no holder here to compact.
        if let Some(agent) = &pane.agent
            && pane.elsewhere.is_none()
            && compaction_line(&agent.harness).is_some()
        {
            agents.push((pane.id, pane.session.clone(), agent.clone()));
        }
    }
    Some((all, agents))
}

pub async fn hibernate(
    state: &Arc<State>,
    project: &str,
    handoff: bool,
    own: Option<String>,
) -> Msg {
    let Some(id) = Id::parse(project) else {
        return error(ErrorCode::BadName, format!("not a project id: {project}"));
    };
    let ws = state.workspace.workspace();
    let Some(p) = ws.projects.iter().find(|p| p.id == id) else {
        return error(ErrorCode::NotFound, format!("no project {project}"));
    };
    let name = p.name.clone();
    if p.hibernated {
        return error(
            ErrorCode::Unsupported,
            format!("project \"{name}\" is already hibernated"),
        );
    }
    let h = &state.hibernations;
    if h.preparing(id) {
        return error(
            ErrorCode::Unsupported,
            format!(
                "project \"{name}\" is already being hibernated; its handoffs are being written"
            ),
        );
    }
    let Some((panes, agents)) = panes_of(&ws, id) else {
        return error(ErrorCode::NotFound, format!("no project {project}"));
    };
    let own = match own.as_deref().map(Id::parse) {
        None => None,
        Some(Some(pane)) if panes.contains(&pane) => Some(pane),
        Some(_) => {
            return error(
                ErrorCode::NotFound,
                format!(
                    "pane {} is not one of project \"{name}\"'s panes",
                    own.unwrap_or_default()
                ),
            );
        }
    };
    let agents: Vec<(AgentPane, bool)> = agents
        .into_iter()
        .map(|a| {
            let running = state.agents.state_of(a.0) == Some(AgentState::Running);
            (a, running)
        })
        .collect();
    // Reading transcripts: off the async threads.
    let Ok((jobs, ready)) =
        tokio::task::spawn_blocking(move || jobs_for(agents, own, handoff)).await
    else {
        return error(ErrorCode::Internal, "the handoff jobs could not be planned");
    };
    if jobs.iter().any(|j| match j {
        Job::Pane { pane, .. } => lock(&h.live).contains(pane),
        Job::Own { .. } => false,
    }) {
        return error(
            ErrorCode::Unsupported,
            format!(
                "project \"{name}\" is still finishing a compaction it was asked for; try again in a moment"
            ),
        );
    }
    let compacting = jobs.len() as u32;
    let own_answer = own.map(|_| {
        if jobs.iter().any(|j| matches!(j, Job::Own { .. })) {
            "compact".to_owned()
        } else {
            "none".to_owned()
        }
    });
    let awaiting: BTreeSet<Id> = jobs.iter().map(Job::pane).collect();
    let cancelled = Arc::new(AtomicBool::new(false));
    {
        let mut running = lock(&h.running);
        if running.contains_key(&id) {
            return error(
                ErrorCode::Unsupported,
                format!(
                    "project \"{name}\" is already being hibernated; its handoffs are being written"
                ),
            );
        }
        lock(&h.failures).remove(&id);
        let mut prep = Preparation::new(id, panes, awaiting);
        // A handoff already: recorded at put-away, nothing typed.
        prep.compacted.extend(ready);
        running.insert(
            id,
            Running {
                prep,
                cancelled: cancelled.clone(),
            },
        );
    }
    if jobs.is_empty() && own.is_none() {
        // Nothing to wait on: put away before answering.
        run(state.clone(), id, jobs, cancelled).await;
        if let Some((_, reason)) = lock(&h.failures).get(&id) {
            return error(ErrorCode::Internal, format!("not hibernated: {reason}"));
        }
        return Msg::Hibernating {
            compacting: 0,
            own: None,
        };
    }
    let st = state.clone();
    tokio::spawn(async move {
        if own.is_some() {
            // The asking pane hears its answer before its project goes.
            tokio::time::sleep(OWN_ANSWER_GRACE).await;
        }
        run(st, id, jobs, cancelled).await;
    });
    Msg::Hibernating {
        compacting,
        own: own_answer,
    }
}

/// One job per agent with a conversation to compact, and the agents whose
/// conversation is compacted already (a handoff as it is). An agent with
/// nothing in its conversation yet is left out of both.
fn jobs_for(
    agents: Vec<(AgentPane, bool)>,
    own: Option<Id>,
    handoff: bool,
) -> (Vec<Job>, BTreeSet<Id>) {
    let mut jobs = Vec::new();
    let mut ready = BTreeSet::new();
    if !handoff {
        return (jobs, ready);
    }
    let home = home();
    for ((pane, session, agent), mid_turn) in agents {
        match compact::handoff(&home, &agent) {
            Handoff::Nothing => {}
            Handoff::Ready => {
                ready.insert(pane);
            }
            Handoff::Needed if Some(pane) == own => {
                let from = compact::transcript_end(&home, &agent);
                jobs.push(Job::Own { pane, agent, from });
            }
            Handoff::Needed => jobs.push(Job::Pane {
                pane,
                session,
                agent,
                mid_turn,
            }),
        }
    }
    (jobs, ready)
}

/// A pane's place in `live` while its job runs, however the job ends.
struct LiveJob {
    live: Arc<Mutex<HashSet<Id>>>,
    pane: Id,
}

impl LiveJob {
    fn start(live: &Arc<Mutex<HashSet<Id>>>, pane: Id) -> LiveJob {
        lock(live).insert(pane);
        LiveJob {
            live: live.clone(),
            pane,
        }
    }
}

impl Drop for LiveJob {
    fn drop(&mut self) {
        lock(&self.live).remove(&self.pane);
    }
}

/// A job's answer: sent once, and if the job ends without sending one (it
/// panicked), a failure, so its project is left awake rather than
/// `writing` until a wake or a cancel.
struct Reply {
    tx: Option<mpsc::UnboundedSender<(Id, PaneResult)>>,
    pane: Id,
}

impl Reply {
    fn send(mut self, result: PaneResult) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send((self.pane, result));
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let reason = "its handoff stopped unexpectedly".to_owned();
            let _ = tx.send((self.pane, PaneResult::Failed(reason)));
        }
    }
}

enum Job {
    Pane {
        pane: Id,
        session: String,
        agent: AgentInfo,
        mid_turn: bool,
    },
    Own {
        pane: Id,
        agent: AgentInfo,
        /// Where its transcript ended before the reply; none if unreadable.
        from: Option<u64>,
    },
}

impl Job {
    fn pane(&self) -> Id {
        match self {
            Job::Pane { pane, .. } | Job::Own { pane, .. } => *pane,
        }
    }
}

/// Runs every pane's job at once and settles the project when they are
/// done, or as soon as one fails, the attempt is cancelled, or a pane is
/// added to the project or closed.
async fn run(state: Arc<State>, project: Id, jobs: Vec<Job>, cancelled: Arc<AtomicBool>) {
    // Called off before any job started (inside the asking pane's grace):
    // nothing is read or typed.
    if !state.hibernations.preparing(project) || cancelled.load(Ordering::SeqCst) {
        return;
    }
    let (tx, mut rx) = mpsc::unbounded_channel();
    let timing = state.hibernations.timing;
    let holders = state.registry.holders().to_path_buf();
    let home = home();
    for job in jobs {
        let (tx, cancelled, holders, home) =
            (tx.clone(), cancelled.clone(), holders.clone(), home.clone());
        let live = LiveJob::start(&state.hibernations.live, job.pane());
        let reply = Reply {
            tx: Some(tx),
            pane: job.pane(),
        };
        tokio::task::spawn_blocking(move || {
            let _live = live;
            let result = match job {
                Job::Pane {
                    session,
                    agent,
                    mid_turn,
                    ..
                } => compact::compact(
                    &HolderPane { holders, session },
                    &home,
                    &agent,
                    mid_turn,
                    &timing,
                    &cancelled,
                ),
                Job::Own { agent, from, .. } => {
                    compact::await_own(&home, &agent, from, &timing, &cancelled)
                }
            };
            reply.send(result);
        });
    }
    drop(tx);
    let mut changes = state.workspace.subscribe();
    // Nothing to wait on: straight to the put-away.
    let mut outcome = {
        let mut running = lock(&state.hibernations.running);
        match running.get_mut(&project) {
            Some(r) if r.prep.awaiting.is_empty() => {
                Some(Outcome::PutAway(r.prep.compacted.clone()))
            }
            Some(_) => None,
            None => return,
        }
    };
    while outcome.is_none() {
        tokio::select! {
            done = rx.recv() => {
                let Some((pane, result)) = done else {
                    // Every job has answered (`Reply`): not reached, but
                    // never leave the project `writing`.
                    state.hibernations.cancel(project);
                    return;
                };
                let mut running = lock(&state.hibernations.running);
                let Some(r) = running.get_mut(&project) else { return };
                outcome = r.prep.finish(pane, &result);
            }
            changed = changes.recv() => {
                if changed.is_err() && matches!(changed, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                    return;
                }
                let ws = state.workspace.workspace();
                let same = {
                    let running = lock(&state.hibernations.running);
                    let Some(r) = running.get(&project) else { return };
                    panes_of(&ws, project).is_some_and(|(now, _)| r.prep.describes(&now))
                };
                if !same {
                    state.hibernations.cancel(project);
                    return;
                }
            }
        }
    }
    match outcome {
        Some(Outcome::LeftAwake { pane, reason }) => {
            if state.hibernations.cancel(project) {
                lock(&state.hibernations.failures).insert(project, (pane, reason));
            }
        }
        Some(Outcome::PutAway(compacted)) => put_away(&state, project, &compacted).await,
        None => {}
    }
}

/// Saves the compacted panes' records, then hibernates the project. The
/// project must still be the one the attempt started with.
async fn put_away(state: &Arc<State>, project: Id, compacted: &BTreeSet<Id>) {
    let fail = |pane: Id, reason: &str| {
        if state.hibernations.cancel(project) {
            lock(&state.hibernations.failures).insert(project, (pane, reason.to_owned()));
        }
    };
    let ws = state.workspace.workspace();
    let Some(p) = ws.projects.iter().find(|p| p.id == project) else {
        state.hibernations.cancel(project);
        return;
    };
    let still_preparing = {
        let running = lock(&state.hibernations.running);
        match running.get(&project) {
            Some(r) => panes_of(&ws, project).is_some_and(|(now, _)| r.prep.describes(&now)),
            None => return,
        }
    };
    if p.hibernated || !still_preparing {
        state.hibernations.cancel(project);
        return;
    }
    let dir = records_dir(&state.state_root);
    let panes: Vec<Pane> = p
        .tabs
        .iter()
        .flat_map(|t| t.root.panes())
        .cloned()
        .collect();
    // Transcripts and durable writes: off the async threads.
    let saving = {
        let (dir, compacted) = (dir.clone(), compacted.clone());
        tokio::task::spawn_blocking(move || save_records(&dir, project, &panes, &compacted))
    };
    let saved = match saving.await {
        Ok(Ok(saved)) => saved,
        Ok(Err(pane)) => {
            fail(pane, "its record could not be saved");
            return;
        }
        Err(_) => {
            let pane = compacted.iter().next().copied().unwrap_or(project);
            fail(pane, "its record could not be saved");
            return;
        }
    };
    // Still ours? A cancel since leaves it awake, and its records go.
    if !state.hibernations.cancel(project) {
        remove_all(dir, saved).await;
        return;
    }
    let edit = Edit::SetHibernated {
        project,
        hibernated: true,
    };
    if let Err(e) = state
        .workspace
        .edit(&state.registry, &state.holder_exe, edit)
        .await
    {
        remove_all(dir, saved).await;
        let reason = match e {
            Msg::Error { message, .. } => message,
            other => format!("{other:?}"),
        };
        let pane = compacted.iter().next().copied().unwrap_or(project);
        lock(&state.hibernations.failures).insert(project, (pane, reason));
    }
}

/// Writes a record for each compacted pane, and removes any other pane's
/// (one left by a crash between an earlier save and its put-away must not
/// be woken from). The panes saved, or the pane whose record could not be
/// (the others saved are removed again).
fn save_records(
    dir: &Path,
    project: Id,
    panes: &[Pane],
    compacted: &BTreeSet<Id>,
) -> Result<Vec<Id>, Id> {
    let home = home();
    let mut saved = Vec::new();
    for pane in panes {
        if !compacted.contains(&pane.id) {
            remove(dir, pane.id);
            continue;
        }
        let Some(agent) = pane.agent.clone() else {
            continue;
        };
        let title = transcripts::find(&home, &agent)
            .and_then(|path| transcripts::read_tail(&path, 1 << 20).ok())
            .and_then(|tail| title(&agent.harness, &tail));
        let record = HandoffRecord {
            pane: pane.id,
            project,
            agent,
            title,
            requested_at: now(),
        };
        if save(dir, &record).is_err() {
            for saved in saved {
                remove(dir, saved);
            }
            return Err(pane.id);
        }
        saved.push(pane.id);
    }
    Ok(saved)
}

async fn remove_all(dir: PathBuf, panes: Vec<Id>) {
    let _ = tokio::task::spawn_blocking(move || {
        for pane in panes {
            remove(&dir, pane);
        }
    })
    .await;
}

/// The handoff state a pane shows: `writing`, `failed`, or `ready` for a
/// hibernated pane with a record.
pub fn pane_state(state: &State, pane: &Pane, hibernated: bool) -> Option<&'static str> {
    if state.hibernations.writing(pane.id) {
        Some("writing")
    } else if state.hibernations.failure(pane.id).is_some() {
        Some("failed")
    } else if hibernated && load_for(&records_dir(&state.state_root), pane).is_some() {
        Some("ready")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_that_panics_still_answers_with_a_failure() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let pane = Id::random();
        let job = std::thread::spawn(move || {
            let _reply = Reply { tx: Some(tx), pane };
            panic!("a job that never answers");
        });
        assert!(job.join().is_err());
        match rx.try_recv() {
            Ok((p, PaneResult::Failed(_))) => assert_eq!(p, pane),
            other => panic!("no failure from the panicked job: {other:?}"),
        }
    }

    #[test]
    fn a_job_answers_once() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let pane = Id::random();
        Reply { tx: Some(tx), pane }.send(PaneResult::Compacted);
        assert_eq!(rx.try_recv().ok(), Some((pane, PaneResult::Compacted)));
        assert!(rx.try_recv().is_err());
    }
}
