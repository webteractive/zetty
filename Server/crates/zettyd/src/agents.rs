//! The agent in each pane, as the server sees it: hook reports come in,
//! probes of each pane's foreground program confirm the agent is still
//! there, and status changes go out to subscribers. The conversation (what
//! resuming needs) is saved with the workspace, only when it changes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast;
use zetty_model::agents::{
    AgentBoard, AgentInfo, AgentReport, AgentState, ApplyResult, PaneAgent, ReportSource,
    StatusChange,
};
use zetty_model::{Edit, Id};
use zetty_proto::{ErrorCode, Msg, SessionInfo};

use crate::api::State;
use crate::holder_pane::HolderPane;
use zetty_agent_core::foreground::PaneForeground;
use zetty_agent_core::pane_handoff::Handoffs;
use zetty_agent_core::restart::Restarts;
use zetty_agent_core::seams::Pane;

/// How often each pane with an agent is probed (the app's tick).
/// `ZETTY_PROBE_SECS` overrides it.
pub const PROBE_EVERY: Duration = Duration::from_secs(2);

pub struct Agents {
    board: Mutex<AgentBoard>,
    /// What subscribers are pushed: `AgentStatus` and `AgentAttention`.
    changes: broadcast::Sender<Msg>,
    /// Panes whose agent reported its own end, and how many probes in a row
    /// have since seen the shell in front. The saved conversation is
    /// forgotten only once the probe confirms it: a shutdown's SIGTERM runs
    /// Claude's SessionEnd hook too, and that conversation must resume.
    ending: Mutex<HashMap<Id, u32>>,
    /// The core's restarts and handoffs, one job per pane at a time.
    pub restarts: Restarts,
    pub handoffs: Handoffs,
    /// Where the board is kept for the next start (`kept_in`), if it is.
    kept: Option<PathBuf>,
}

impl Default for Agents {
    fn default() -> Agents {
        Agents {
            board: Mutex::new(AgentBoard::default()),
            changes: broadcast::channel(256).0,
            ending: Mutex::new(HashMap::new()),
            restarts: Restarts::default(),
            handoffs: Handoffs::default(),
            kept: None,
        }
    }
}

impl Agents {
    /// Drops what the board knows of the pane's agent, and any end it
    /// reported: the server is starting it again (`Wake`), and until the
    /// started harness reports, the probe leaves the pane alone, as after a
    /// reboot. Without this, a shell slow to start reads to the probe as
    /// the agent's end and the kept conversation is forgotten.
    pub fn forget(&self, pane: Id) {
        locked(&self.board).clear(pane);
        locked(&self.ending).remove(&pane);
        self.keep();
    }

    /// A board kept in `file` (`KEPT`) and read back from it, as the app
    /// replays its event log: without it a restarted server (an update, a
    /// `zetty migrate`) knew no agent until each ran a hook again, so every
    /// Claude that had gone quiet read as busy to a hibernate. Each report
    /// is replayed (quiet; a stale running one waits for the probe) for a
    /// pane `awake` still names. Not after a reboot (`replay` false): those
    /// panes are new sessions whose agents are being resumed.
    pub fn kept_in(file: PathBuf, replay: bool, awake: impl Fn(Id) -> bool) -> Agents {
        let agents = Agents {
            kept: Some(file.clone()),
            ..Agents::default()
        };
        if replay {
            let reports: Vec<AgentReport> = std::fs::read(&file)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default();
            let t = now();
            let mut board = agents.board();
            for r in reports.into_iter().filter(|r| awake(r.pane)) {
                board.apply(r, true, t);
            }
        }
        agents.keep();
        agents
    }

    /// Writes the board for the next start. Not durable on purpose: a
    /// reboot never replays it, and a lost write costs only a hook's wait.
    fn keep(&self) {
        let Some(file) = &self.kept else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec(&self.board().latest()) else {
            return;
        };
        let tmp = file.with_extension("json.tmp");
        if let Err(e) = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, file)) {
            eprintln!("zettyd: could not keep the agents' status: {e}");
        }
    }
}

/// The file in the state folder the board is kept in.
pub const KEPT: &str = "agents.json";

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What is in front of a pane's terminal, as its holder tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Front {
    /// The session's own program (the shell) is in front.
    Shell,
    /// Another program is, named when the holder could tell.
    Program(Option<String>),
    /// The holder could not tell: never read as either.
    Unknown,
}

/// Decided from the process group in front, which every holder sends; the
/// name (`foreground`) only names it, and is missing from older holders.
pub fn front(info: &SessionInfo) -> Front {
    match info.foreground_pgid {
        None => Front::Unknown,
        Some(pg) if pg == info.child_pid => Front::Shell,
        Some(_) => Front::Program(info.foreground.clone()),
    }
}

impl Agents {
    fn board(&self) -> MutexGuard<'_, AgentBoard> {
        locked(&self.board)
    }

    /// Where pushes go, for the core's job events.
    pub fn pushes(&self) -> broadcast::Sender<Msg> {
        self.changes.clone()
    }

    /// What the board shows for the pane's agent.
    pub fn status_of(&self, pane: Id) -> Option<PaneAgent> {
        self.board().status(pane).cloned()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Msg> {
        self.changes.subscribe()
    }

    /// The state of the agent in `pane`, if one has reported.
    pub fn state_of(&self, pane: Id) -> Option<AgentState> {
        self.board().status(pane).map(|a| a.state)
    }

    /// Every pane's status, keyed by pane id.
    pub fn all(&self) -> serde_json::Value {
        let board = self.board();
        let map: serde_json::Map<_, _> = board
            .all()
            .into_iter()
            .map(|(id, a)| (id.to_string(), serde_json::to_value(a).unwrap_or_default()))
            .collect();
        serde_json::Value::Object(map)
    }

    /// Every status, as the messages a lagging subscriber is sent again.
    pub fn all_msgs(&self) -> Vec<Msg> {
        self.board()
            .all()
            .into_iter()
            .map(|(id, agent)| status_msg(&StatusChange { pane: id, agent }))
            .collect()
    }
}

pub fn status_msg(c: &StatusChange) -> Msg {
    Msg::AgentStatus {
        pane: c.pane.to_string(),
        agent: serde_json::to_value(&c.agent).unwrap_or_default(),
    }
}

/// What subscribers are told when a pane's shown status moves: the new
/// status, or the last one marked ended once the agent is gone.
fn change_of(
    pane: Id,
    before: Option<PaneAgent>,
    after: Option<PaneAgent>,
    now: f64,
) -> Option<StatusChange> {
    let shown = |a: &PaneAgent| (a.harness.clone(), a.state, a.session.clone());
    match (before, after) {
        (before, Some(agent)) => (before.as_ref().map(shown) != Some(shown(&agent)))
            .then_some(StatusChange { pane, agent }),
        (Some(mut agent), None) => {
            agent.state = AgentState::Ended;
            agent.updated = now;
            Some(StatusChange { pane, agent })
        }
        (None, None) => None,
    }
}

/// Pushes a question or a finished turn the board just saw (D6).
fn attention(state: &Arc<State>, pane: Id, result: &ApplyResult) {
    if result.raised_attention || result.finished {
        let _ = state.agents.changes.send(Msg::AgentAttention {
            pane: pane.to_string(),
            raised: result.raised_attention,
            finished: result.finished,
        });
    }
}

/// How an agent's end reached the board, if it did.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    None,
    /// The agent said so; the probe must confirm it before its
    /// conversation is forgotten (`Agents::ending`).
    Reported,
    /// The probe saw the shell back in front.
    Seen,
}

/// zettyd's own rule on top of the board (it has no replay): a running or
/// waiting status older than the board's replay age, whose pane the probe
/// has just seen at its shell, is idle. True when it aged.
pub fn age_stale_on_miss(board: &mut AgentBoard, pane: Id, now: f64) -> bool {
    let Some(a) = board.status(pane) else {
        return false;
    };
    if !matches!(a.state, AgentState::Running | AgentState::NeedsAttention)
        || now - a.updated <= AgentBoard::REPLAY_MAX_AGE
    {
        return false;
    }
    let aged = AgentReport {
        pane,
        harness: a.harness.clone(),
        state: AgentState::Idle,
        at: now,
        source: ReportSource::Terminal,
        confirmed_at: None,
        session: None,
        cwd: None,
        loop_id: None,
        config: None,
        message: None,
    };
    // As a replay: quiet, no finished banner for a turn nobody saw end.
    board.apply(aged, true, now).accepted
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

/// A hook's report: folded in, pushed if it changed what shows, and the
/// conversation saved if it is new to the pane.
pub async fn report(state: &Arc<State>, report: serde_json::Value) -> Msg {
    let r: AgentReport = match serde_json::from_value(report) {
        Ok(r) => r,
        Err(e) => return error(ErrorCode::Unsupported, format!("not an agent report: {e}")),
    };
    let pane = r.pane;
    if state.workspace.workspace().find_pane(pane).is_none() {
        return error(ErrorCode::NotFound, format!("no pane {pane}"));
    }
    let reported_end = r.state == AgentState::Ended;
    crate::pane_handoff::observe(state, pane, &r.harness, r.state, r.session.as_deref());
    crate::wake::observe(state, pane).await;
    let (change, end) = {
        let mut board = state.agents.board();
        let before = board.status(pane).cloned();
        let t = now();
        let result = board.apply(r, false, t);
        let end = if result.accepted && reported_end {
            End::Reported
        } else {
            End::None
        };
        attention(state, pane, &result);
        (change_of(pane, before, board.status(pane).cloned(), t), end)
    };
    settle(state, pane, change, end).await;
    Msg::Reported
}

/// Pushes a change, and keeps the workspace's record of the pane's agent in
/// step: the conversation once the harness names it, nothing once it has
/// ended. An end the probe saw is certain; a reported one waits for the
/// probe (`Agents::ending`).
async fn settle(state: &Arc<State>, pane: Id, change: Option<StatusChange>, end: End) {
    if let Some(c) = &change {
        let _ = state.agents.changes.send(status_msg(c));
    }
    if change.is_some() || end != End::None {
        state.agents.keep();
    }
    let status = state.agents.board().status(pane).cloned();
    match (status, end) {
        (None, End::Reported) => {
            locked(&state.agents.ending).entry(pane).or_insert(0);
        }
        (None, End::Seen) => {
            locked(&state.agents.ending).remove(&pane);
            save_agent(state, pane, None).await;
        }
        (None, End::None) => {}
        (Some(status), _) => {
            locked(&state.agents.ending).remove(&pane);
            // Nothing to keep until the harness names its conversation.
            if let Some(keep) = status.info() {
                save_agent(state, pane, Some(keep)).await;
            }
        }
    }
}

async fn save_agent(state: &Arc<State>, pane: Id, keep: Option<AgentInfo>) {
    let saved = state
        .workspace
        .workspace()
        .find_pane(pane)
        .map(|(_, _, p)| p.agent.clone());
    if let Some(saved) = saved
        && saved != keep
    {
        let _ = state
            .workspace
            .edit(
                &state.registry,
                &state.holder_exe,
                Edit::SetAgent { pane, agent: keep },
            )
            .await;
    }
}

fn probe_every() -> Duration {
    std::env::var("ZETTY_PROBE_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&s| s > 0)
        .map(Duration::from_secs)
        .unwrap_or(PROBE_EVERY)
}

pub async fn run_probes(state: Arc<State>) {
    let every = probe_every();
    loop {
        tokio::time::sleep(every).await;
        probe_round(&state).await;
    }
}

/// Asks each awake pane whose agent has not ended, or reported its end,
/// what is in front of it.
async fn probe_round(state: &Arc<State>) {
    let ws = state.workspace.workspace();
    let watched: Vec<(Id, Option<String>)> = {
        let mut board = state.agents.board();
        let mut ending = locked(&state.agents.ending);
        let mut ids: Vec<Id> = board
            .all()
            .into_iter()
            .map(|(id, _)| id)
            .chain(ending.keys().copied())
            .collect();
        ids.sort();
        ids.dedup();
        let (here, gone): (Vec<Id>, Vec<Id>) =
            ids.into_iter().partition(|id| ws.find_pane(*id).is_some());
        for id in gone {
            board.clear(id);
            ending.remove(&id);
        }
        here.into_iter()
            .filter_map(|id| ws.find_pane(id))
            .map(|(project, _, pane)| {
                // A pane in zmx or the app has no holder here to ask.
                let here = !project.hibernated && pane.elsewhere.is_none();
                (pane.id, here.then(|| pane.session.clone()))
            })
            .collect()
    };
    for (pane, session) in watched {
        let Some(session) = session.filter(|s| state.registry.get(s).is_some()) else {
            continue;
        };
        let pane_handle = HolderPane {
            holders: state.registry.holders().to_path_buf(),
            session,
        };
        let front = tokio::task::spawn_blocking(move || pane_handle.foreground()).await;
        // What could not be read says nothing either way (D9); a nested
        // shell is the shell, as in the app (D8).
        let reading = match front {
            Ok(PaneForeground::Shell) => String::new(),
            Ok(PaneForeground::Tool { name, .. }) => name,
            Ok(PaneForeground::Unknown) | Err(_) => continue,
        };
        let present = !reading.is_empty();
        let confirmed_end = {
            let mut ending = locked(&state.agents.ending);
            match ending.get_mut(&pane) {
                Some(seen) if !present => {
                    *seen += 1;
                    *seen >= AgentBoard::PROBE_MISSES_TO_END
                }
                Some(seen) => {
                    *seen = 0;
                    false
                }
                None => false,
            }
        };
        if confirmed_end {
            locked(&state.agents.ending).remove(&pane);
            save_agent(state, pane, None).await;
            continue;
        }
        let (change, end) = {
            let mut board = state.agents.board();
            let before = board.status(pane).cloned();
            let t = now();
            let result = board.observe_foreground(pane, Some(&reading), t);
            if let Some(r) = &result {
                attention(state, pane, r);
            }
            if !present && result.as_ref().is_some_and(|r| !r.accepted) {
                age_stale_on_miss(&mut board, pane, t);
            }
            let after = board.status(pane).cloned();
            let end = if after.is_none() {
                End::Seen
            } else {
                End::None
            };
            (change_of(pane, before, after, t), end)
        };
        if change.is_some() {
            settle(state, pane, change, end).await;
        }
    }
}

/// Why the server cannot reach a pane in zmx or the app.
pub fn lives_elsewhere(e: &zetty_model::Elsewhere) -> &'static str {
    match e {
        zetty_model::Elsewhere::Zmx { .. } => {
            "the pane lives in zmx until it next restarts or hibernates; ask the app"
        }
        zetty_model::Elsewhere::App => {
            "the pane lives in the app until it next restarts or hibernates; ask the app"
        }
    }
}
