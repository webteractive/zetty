//! `Hibernate` with handoffs, run by the agent core (`zetty_agent_core::
//! hibernate`): a record per agent pane is taken first, every agent that
//! needs it compacts its conversation, and the project is put away only
//! when all have; one failure leaves it awake, marked `kept_awake`. The
//! client is answered at once. Nothing reaches disk before the put-away, so
//! a cancelled attempt (or a server restarted during one) leaves the
//! project as it was. Before its sessions end, a Codex is told to stop what
//! it runs and a shell at its prompt is asked to `exit`
//! (`.hydra/rules/hibernation-handoffs.md`).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc;
use zetty_agent_core::compact::{self, Handoff, Timing};
use zetty_agent_core::foreground::{PaneForeground, ProcessTable};
use zetty_agent_core::hibernate::{
    Compactor, EXIT_INPUT, HibernateKind, HibernatePane, HibernationRun, RunOutcome,
    TEARDOWN_GRACE, capture_records, codex_panes, save_put_away, stop_codex_terminals,
    teardown_plan,
};
use zetty_agent_core::records::{HandoffRecord, RecordStore};
use zetty_agent_core::seams::{Pane as _, SystemClock};
use zetty_agent_core::transcripts;
use zetty_model::agents::{AgentState, PaneAgent};
use zetty_model::{Edit, Id, Pane, Workspace};
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;
use crate::holder_pane::HolderPane;
use crate::pane_handoff;
use crate::registry::holder_call;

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

/// How long the asking pane's answer gets before its project's run starts.
const OWN_ANSWER_GRACE: Duration = Duration::from_millis(500);
/// How often the project's panes are read for a person typing (B12).
const TYPING_POLL: Duration = Duration::from_secs(1);
const HOLDER_TIMEOUT: Duration = Duration::from_secs(2);

struct Running {
    /// Set once the core's run has started (after the asking pane's grace).
    run: Option<HibernationRun>,
    /// The panes asked to compact, until the run says.
    awaiting: BTreeSet<Id>,
    cancelled: Arc<AtomicBool>,
}

/// The hibernates in progress, and the last failure of each project.
pub struct Hibernations {
    running: Mutex<HashMap<Id, Running>>,
    failures: Mutex<HashMap<Id, (Id, String)>>,
    /// Compactions in flight across attempts: one still running from an
    /// attempt called off is waited on by the next (B4).
    compactor: Compactor,
    /// Fires when a pane's handoff state may have changed: subscribers are
    /// pushed `Handoffs` again.
    changed: tokio::sync::broadcast::Sender<()>,
}

impl Default for Hibernations {
    fn default() -> Hibernations {
        Hibernations {
            running: Mutex::new(HashMap::new()),
            failures: Mutex::new(HashMap::new()),
            compactor: Compactor::with_timing(timing()),
            changed: tokio::sync::broadcast::channel(16).0,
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
    /// Told whenever a handoff state may have changed.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<()> {
        self.changed.subscribe()
    }

    /// A handoff state may have changed.
    pub fn touched(&self) {
        let _ = self.changed.send(());
    }

    /// Whether the pane's handoff is being written now.
    pub fn writing(&self, pane: Id) -> bool {
        let id = pane.to_string();
        lock(&self.running).values().any(|r| match &r.run {
            Some(run) => run.writing().contains(&id),
            None => r.awaiting.contains(&pane),
        })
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

    /// Stops waiting: the project stays awake. No key is typed after this;
    /// a compaction already under way finishes on its own and is not
    /// counted.
    pub fn cancel(&self, project: Id) -> bool {
        let Some(r) = lock(&self.running).remove(&project) else {
            return false;
        };
        r.cancelled.store(true, Ordering::SeqCst);
        if let Some(run) = r.run {
            run.cancel("called off");
        }
        self.touched();
        true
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

/// The app's handoffs for panes zettyd now holds, moved into zettyd's
/// store under zettyd's ids (the app files them under its upper-case UUIDs,
/// with the project's folder): a Server Project the app hibernated before
/// handing hibernation over wakes from them. One zettyd already has is
/// left where it is. How many came in.
///
/// A record whose conversation its pane's agent is already running is
/// spent, not waiting: a wake that resumed it left the file behind (an app
/// before the handover did). It is dropped, here and in zettyd's own store,
/// never brought in: kept, an awake project showed "handoff: ready", and a
/// later wake could resume from that old brief.
pub fn import_app_records(store: &RecordStore, app: &RecordStore, ws: &Workspace) -> usize {
    let spent = |id: Id, r: &HandoffRecord| {
        ws.find_pane(id).is_some_and(|(project, _, pane)| {
            !project.hibernated
                && pane
                    .agent
                    .as_ref()
                    .is_some_and(|a| a.session == r.session_id)
        })
    };
    store.sweep(&|r| Id::parse(&r.surface).is_none_or(|id| !spent(id, r)));
    let mut moved = 0;
    for r in app.all() {
        let Some(id) = Id::parse(&r.surface.to_lowercase().replace('-', "")) else {
            continue;
        };
        if spent(id, &r) {
            app.remove(&r.surface);
            continue;
        }
        let Some(project) = ws.projects.iter().find(|p| {
            p.tabs
                .iter()
                .any(|t| t.root.panes().iter().any(|q| q.id == id))
        }) else {
            continue;
        };
        if store.load(&id.to_string()).is_some() {
            continue;
        }
        let mut ours = r.clone();
        ours.surface = id.to_string();
        ours.project = Some(project.id.to_string());
        if store.save(&ours).is_ok() {
            app.remove(&r.surface);
            moved += 1;
        }
    }
    moved
}

pub fn store(state_root: &Path) -> RecordStore {
    RecordStore {
        dir: records_dir(state_root),
    }
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_default()
}

fn now_ms() -> i64 {
    (now() * 1000.0) as i64
}

/// The project's panes this server holds, each with its tab's title.
fn held_panes(ws: &Workspace, project: Id) -> Vec<(Pane, String)> {
    ws.projects
        .iter()
        .filter(|p| p.id == project)
        .flat_map(|p| &p.tabs)
        .flat_map(|t| {
            t.root
                .panes()
                .into_iter()
                .map(|q| (q.clone(), t.title.clone()))
        })
        .filter(|(q, _)| q.elsewhere.is_none())
        .collect()
}

/// Every pane of the project, wherever it lives: a pane added or closed
/// calls the attempt off.
fn all_panes(ws: &Workspace, project: Id) -> Option<BTreeSet<Id>> {
    let p = ws.projects.iter().find(|p| p.id == project)?;
    Some(
        p.tabs
            .iter()
            .flat_map(|t| t.root.panes())
            .map(|q| q.id)
            .collect(),
    )
}

fn holder(state: &State, pane: &Pane) -> Arc<HolderPane> {
    Arc::new(HolderPane {
        holders: state.registry.holders().to_path_buf(),
        session: pane.session.clone(),
    })
}

fn boards(state: &State, panes: &[(Pane, String)]) -> HashMap<Id, PaneAgent> {
    panes
        .iter()
        .filter_map(|(p, _)| state.agents.status_of(p.id).map(|b| (p.id, b)))
        .collect()
}

pub async fn hibernate(
    state: &Arc<State>,
    project: &str,
    handoff: bool,
    own: Option<String>,
    kind: HibernateKind,
) -> Msg {
    let Some(id) = Id::parse(project) else {
        return error(ErrorCode::BadName, format!("not a project id: {project}"));
    };
    let ws = state.workspace.workspace();
    let Some(p) = ws.projects.iter().find(|p| p.id == id) else {
        return error(ErrorCode::NotFound, format!("no project {project}"));
    };
    let name = p.name.clone();
    // The app's words. zettyd holds no window, so "the only project" (the
    // app's other refusal) is not one here.
    if p.home {
        return error(ErrorCode::Unsupported, "Home can't be hibernated");
    }
    if p.hibernated {
        return error(
            ErrorCode::Unsupported,
            format!("project \"{name}\" is already hibernated"),
        );
    }
    let already = || {
        error(
            ErrorCode::Unsupported,
            format!(
                "project \"{name}\" is already being hibernated; its handoffs are being written"
            ),
        )
    };
    if state.hibernations.preparing(id) {
        return already();
    }
    let Some(every) = all_panes(&ws, id) else {
        return error(ErrorCode::NotFound, format!("no project {project}"));
    };
    let own = match own.as_deref().map(Id::parse) {
        None => None,
        Some(Some(pane)) if every.contains(&pane) => Some(pane),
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
    let held = held_panes(&ws, id);
    let board = boards(state, &held);
    let ctx = pane_handoff::ctx(state);
    let handles: Vec<Arc<HolderPane>> = held.iter().map(|(q, _)| holder(state, q)).collect();
    // Fronts, the harness's store and transcripts: off the async threads.
    let planning = {
        let ctx = ctx.clone();
        let project = id.to_string();
        tokio::task::spawn_blocking(move || {
            let panes: Vec<HibernatePane> = held
                .iter()
                .zip(handles)
                .map(|((q, title), handle)| {
                    let front = handle.foreground();
                    // hibernate-after leaves out a conversation quiet for
                    // over a week (`writes_handoff`).
                    let last_activity = match kind {
                        HibernateKind::Manual => None,
                        HibernateKind::Automatic => q
                            .agent
                            .as_ref()
                            .and_then(|a| transcripts::modification_date(&ctx.home, a)),
                    };
                    HibernatePane {
                        // Only an agent in front hands off.
                        facts: pane_handoff::facts_of(
                            q,
                            &front,
                            board.get(&q.id),
                            &ctx.accounts,
                            false,
                        ),
                        pane: handle,
                        // The conversation's own title wins once it compacts.
                        title: (!title.is_empty()).then(|| title.clone()),
                        last_activity,
                    }
                })
                .collect();
            let records = if handoff {
                capture_records(
                    &project,
                    &panes,
                    kind,
                    now(),
                    &ctx.home,
                    &ctx.accounts,
                    &mut BTreeSet::new(),
                )
            } else {
                Vec::new()
            };
            let needed: BTreeSet<Id> = records
                .iter()
                .filter(|r| compact::handoff(&ctx.home, &r.agent_info()) == Handoff::Needed)
                .filter_map(|r| Id::parse(&r.surface))
                .collect();
            (panes, records, needed)
        })
    };
    let Ok((panes, records, needed)) = planning.await else {
        return error(ErrorCode::Internal, "the handoffs could not be planned");
    };
    let compacting = needed.len() as u32;
    // The asking agent compacts itself, or is told nothing is needed (B5).
    let own_answer = own.map(|o| {
        if needed.contains(&o) {
            "compact"
        } else {
            "none"
        }
        .to_owned()
    });
    let cancelled = Arc::new(AtomicBool::new(false));
    {
        let mut running = lock(&state.hibernations.running);
        if running.contains_key(&id) {
            return already();
        }
        lock(&state.hibernations.failures).remove(&id);
        running.insert(
            id,
            Running {
                run: None,
                awaiting: needed.clone(),
                cancelled: cancelled.clone(),
            },
        );
    }
    state.hibernations.touched();
    let job = Job {
        project: id,
        every,
        records,
        panes,
        own,
        started_ms: now_ms(),
        cancelled,
        ctx,
    };
    if needed.is_empty() && own.is_none() {
        // Nothing to wait on: put away before answering.
        job.run(state.clone()).await;
        if let Some((_, reason)) = lock(&state.hibernations.failures).get(&id) {
            return error(ErrorCode::Internal, format!("not hibernated: {reason}"));
        }
        return Msg::Hibernating {
            compacting: 0,
            own: None,
        };
    }
    let st = state.clone();
    tokio::spawn(async move {
        if job.own.is_some() {
            // The asking pane hears its answer before anything is done.
            tokio::time::sleep(OWN_ANSWER_GRACE).await;
        }
        job.run(st).await;
    });
    Msg::Hibernating {
        compacting,
        own: own_answer,
    }
}

/// One attempt, from its run's start to its end.
struct Job {
    project: Id,
    every: BTreeSet<Id>,
    records: Vec<HandoffRecord>,
    panes: Vec<HibernatePane>,
    own: Option<Id>,
    started_ms: i64,
    cancelled: Arc<AtomicBool>,
    ctx: Arc<zetty_agent_core::seams::CoreCtx>,
}

impl Job {
    /// Starts the core's run and settles the project when it ends, or calls
    /// it off when a pane is added or closed, or somebody types in one.
    async fn run(self, state: Arc<State>) {
        let project = self.project;
        // Called off inside the asking pane's grace: nothing is read or typed.
        if self.cancelled.load(Ordering::SeqCst) || !state.hibernations.preparing(project) {
            return;
        }
        let sessions: Vec<String> = self
            .panes
            .iter()
            .filter_map(|p| {
                let id = Id::parse(&p.facts.pane)?;
                held_session(&state, project, id)
            })
            .collect();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let done = Box::new(move |o: RunOutcome| {
            let _ = tx.send(o);
        });
        let compactor = state.hibernations.compactor.clone();
        let (records, panes, ctx) = (self.records, self.panes, self.ctx);
        let own = self.own.map(|o| o.to_string());
        let id = project.to_string();
        let Ok((run, _)) = tokio::task::spawn_blocking(move || {
            HibernationRun::start(&id, records, panes, own.as_deref(), ctx, &compactor, done)
        })
        .await
        else {
            fail(&state, project, project, "its handoff stopped unexpectedly").await;
            return;
        };
        {
            let mut running = lock(&state.hibernations.running);
            match running.get_mut(&project) {
                Some(r) => r.run = Some(run),
                None => {
                    drop(running);
                    run.cancel("called off");
                    return;
                }
            }
        }
        let mut changes = state.workspace.subscribe();
        let mut typing = tokio::time::interval(TYPING_POLL);
        typing.tick().await;
        loop {
            tokio::select! {
                outcome = rx.recv() => {
                    match outcome {
                        Some(RunOutcome::PutAway { compacted }) => {
                            put_away(&state, project, &self.every, compacted).await;
                        }
                        Some(RunOutcome::LeftAwake { pane, reason }) => {
                            let pane = Id::parse(&pane).unwrap_or(project);
                            fail(&state, project, pane, &reason).await;
                        }
                        Some(RunOutcome::Cancelled) | None => {
                            state.hibernations.cancel(project);
                        }
                    }
                    return;
                }
                changed = changes.recv() => {
                    if matches!(changed, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                        return;
                    }
                    let ws = state.workspace.workspace();
                    if all_panes(&ws, project).as_ref() != Some(&self.every) {
                        state.hibernations.cancel(project);
                    }
                }
                _ = typing.tick() => {
                    let holders = state.registry.holders().to_path_buf();
                    let (since, sessions) = (self.started_ms, sessions.clone());
                    let typed = tokio::task::spawn_blocking(move || typed_since(&holders, &sessions, since))
                        .await
                        .unwrap_or(false);
                    if typed {
                        state.hibernations.cancel(project);
                    }
                }
            }
        }
    }
}

fn held_session(state: &State, project: Id, pane: Id) -> Option<String> {
    let ws = state.workspace.workspace();
    held_panes(&ws, project)
        .into_iter()
        .find(|(q, _)| q.id == pane)
        .map(|(q, _)| q.session)
}

/// Whether a person typed into any of the sessions since `since_ms` (B12):
/// they are using the project.
fn typed_since(holders: &Path, sessions: &[String], since_ms: i64) -> bool {
    sessions.iter().any(|s| {
        matches!(holder_call(holders, s, Msg::Info, HOLDER_TIMEOUT),
            Ok(Msg::InfoReply(info)) if info.last_input_unix_ms.is_some_and(|t| t > since_ms))
    })
}

/// The project stays awake, marked so auto-hibernate passes it over (B11),
/// with the pane that could not hand off and why.
async fn fail(state: &Arc<State>, project: Id, pane: Id, reason: &str) {
    if !state.hibernations.cancel(project) {
        return;
    }
    lock(&state.hibernations.failures).insert(project, (pane, reason.to_owned()));
    state.hibernations.touched();
    let _ = state
        .workspace
        .edit(
            &state.registry,
            &state.holder_exe,
            Edit::SetKeptAwake {
                project,
                kept_awake: true,
            },
        )
        .await;
}

/// Saves the compacted panes' records, ends the sessions as a person would,
/// then hibernates the project. The project must still be the one the
/// attempt started with.
async fn put_away(
    state: &Arc<State>,
    project: Id,
    every: &BTreeSet<Id>,
    compacted: Vec<HandoffRecord>,
) {
    let ws = state.workspace.workspace();
    let same = ws
        .projects
        .iter()
        .find(|p| p.id == project)
        .is_some_and(|p| !p.hibernated)
        && all_panes(&ws, project).as_ref() == Some(every);
    if !same || !state.hibernations.preparing(project) {
        state.hibernations.cancel(project);
        return;
    }
    let records = store(&state.state_root);
    // Durable writes: off the async threads. Every other record, a
    // handoff waiting to be picked among them, is left as it is (B8).
    let saving = {
        let (records, compacted) = (records.clone(), compacted.clone());
        tokio::task::spawn_blocking(move || save_put_away(&records, &compacted))
    };
    match saving.await {
        Ok(Ok(())) => {}
        Ok(Err(pane)) => {
            let pane = Id::parse(&pane).unwrap_or(project);
            fail(state, project, pane, "its record could not be saved").await;
            return;
        }
        Err(_) => {
            fail(state, project, project, "its record could not be saved").await;
            return;
        }
    }
    let remove_saved = |records: RecordStore, compacted: Vec<HandoffRecord>| {
        tokio::task::spawn_blocking(move || {
            for r in compacted {
                records.remove(&r.surface);
            }
        })
    };
    // Still ours? A cancel since leaves it awake, and its records go.
    if !state.hibernations.cancel(project) {
        let _ = remove_saved(records, compacted).await;
        return;
    }
    teardown(state, project).await;
    let edit = Edit::SetHibernated {
        project,
        hibernated: true,
    };
    if let Err(e) = state
        .workspace
        .edit(&state.registry, &state.holder_exe, edit)
        .await
    {
        let _ = remove_saved(records, compacted).await;
        let reason = match e {
            Msg::Error { message, .. } => message,
            other => format!("{other:?}"),
        };
        lock(&state.hibernations.failures).insert(project, (project, reason));
        state.hibernations.touched();
    }
}

/// Before the project's sessions are ended (B14): each Codex is told to
/// stop the commands its daemon runs, which ending the session would not
/// reach; each shell at its prompt is asked to `exit` and given
/// `TEARDOWN_GRACE` to. What is left is ended with the project.
async fn teardown(state: &Arc<State>, project: Id) {
    let ws = state.workspace.workspace();
    let held = held_panes(&ws, project);
    let statuses: Vec<Option<AgentState>> = held
        .iter()
        .map(|(q, _)| state.agents.state_of(q.id))
        .collect();
    let handles: Vec<(String, Arc<HolderPane>)> = held
        .iter()
        .map(|(q, _)| (q.id.to_string(), holder(state, q)))
        .collect();
    let holders = state.registry.holders().to_path_buf();
    let _ = tokio::task::spawn_blocking(move || {
        let clock = SystemClock;
        let pids: Vec<(String, i32)> = handles
            .iter()
            .filter_map(|(id, h)| {
                match holder_call(&holders, &h.session, Msg::Info, HOLDER_TIMEOUT) {
                    Ok(Msg::InfoReply(info)) => Some((id.clone(), info.child_pid)),
                    _ => None,
                }
            })
            .collect();
        if let Some(table) = ProcessTable::read() {
            let codex = codex_panes(&pids, &table);
            std::thread::scope(|s| {
                for (_, h) in handles.iter().filter(|(id, _)| codex.contains(id)) {
                    s.spawn(|| stop_codex_terminals(h.as_ref(), &clock));
                }
            });
        }
        let fronts: Vec<(String, PaneForeground, Option<AgentState>)> = handles
            .iter()
            .zip(statuses)
            .map(|((id, h), status)| (id.clone(), h.foreground(), status))
            .collect();
        let plan = teardown_plan(&fronts);
        for (id, h) in &handles {
            if plan.exit.contains(id) {
                let _ = h.send(EXIT_INPUT);
            }
        }
        let deadline = now() + TEARDOWN_GRACE;
        loop {
            let alive: BTreeSet<String> = handles
                .iter()
                .filter(|(id, h)| {
                    plan.exit.contains(id)
                        && holder_call(&holders, &h.session, Msg::Info, HOLDER_TIMEOUT).is_ok()
                })
                .map(|(id, _)| id.clone())
                .collect();
            if plan.exits_finished(&alive) || now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    })
    .await;
}

/// Every pane's handoff state, by full pane id (`Handoffs`).
pub fn handoff_states(state: &State) -> std::collections::BTreeMap<String, String> {
    let ws = state.workspace.workspace();
    let mut states = std::collections::BTreeMap::new();
    for p in &ws.projects {
        for t in &p.tabs {
            for pane in t.root.panes() {
                if let Some(s) = pane_state(state, pane, p.hibernated) {
                    states.insert(pane.id.to_string(), s.to_owned());
                }
            }
        }
    }
    states
}

/// The handoff state a pane shows: `writing`, `failed`, or `ready` for a
/// hibernated pane with a record filed under it.
pub fn pane_state(state: &State, pane: &Pane, hibernated: bool) -> Option<&'static str> {
    if state.hibernations.writing(pane.id) {
        Some("writing")
    } else if state.hibernations.failure(pane.id).is_some() {
        Some("failed")
    } else if hibernated
        && store(&state.state_root)
            .load(&pane.id.to_string())
            .is_some()
    {
        Some("ready")
    } else {
        None
    }
}
