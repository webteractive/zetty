//! The agent in each pane, as the server sees it: hook reports come in,
//! probes of each pane's foreground program confirm the agent is still
//! there, and status changes go out to subscribers. The conversation (what
//! resuming needs) is saved with the workspace, only when it changes.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast;
use zetty_model::agents::{AgentBoard, AgentReport, AgentState, StatusChange};
use zetty_model::{Edit, Id};
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;
use crate::registry::holder_call;

/// How often each pane with an agent is probed (the app's tick).
/// `ZETTY_PROBE_SECS` overrides it.
pub const PROBE_EVERY: Duration = Duration::from_secs(2);
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);

pub struct Agents {
    board: Mutex<AgentBoard>,
    changes: broadcast::Sender<StatusChange>,
}

impl Default for Agents {
    fn default() -> Agents {
        Agents {
            board: Mutex::new(AgentBoard::default()),
            changes: broadcast::channel(256).0,
        }
    }
}

impl Agents {
    fn board(&self) -> MutexGuard<'_, AgentBoard> {
        self.board.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<StatusChange> {
        self.changes.subscribe()
    }

    /// Every pane's status, keyed by pane id.
    pub fn all(&self) -> serde_json::Value {
        let board = self.board();
        let map: serde_json::Map<_, _> = board
            .all()
            .map(|(id, a)| (id.to_string(), serde_json::to_value(a).unwrap_or_default()))
            .collect();
        serde_json::Value::Object(map)
    }

    /// Every status, as the messages a lagging subscriber is sent again.
    pub fn all_msgs(&self) -> Vec<Msg> {
        self.board()
            .all()
            .map(|(id, a)| {
                status_msg(&StatusChange {
                    pane: id,
                    agent: a.clone(),
                })
            })
            .collect()
    }
}

pub fn status_msg(c: &StatusChange) -> Msg {
    Msg::AgentStatus {
        pane: c.pane.to_string(),
        agent: serde_json::to_value(&c.agent).unwrap_or_default(),
    }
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
    let change = state.agents.board().report(r, now());
    settle(state, pane, change).await;
    Msg::Reported
}

/// Pushes a change, and keeps the workspace's record of the pane's agent in
/// step: the conversation once the harness names it, nothing once it ends.
async fn settle(state: &Arc<State>, pane: Id, change: Option<StatusChange>) {
    if let Some(c) = &change {
        let _ = state.agents.changes.send(c.clone());
    }
    let Some(status) = state.agents.board().status(pane) else {
        return;
    };
    let keep = if status.state == AgentState::Ended {
        None
    } else {
        status.info()
    };
    if status.state != AgentState::Ended && keep.is_none() {
        return; // no conversation id yet
    }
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

/// Asks each awake pane whose agent has not ended what is in front of it.
async fn probe_round(state: &Arc<State>) {
    let ws = state.workspace.workspace();
    let watched: Vec<(Id, Option<String>)> = {
        let mut board = state.agents.board();
        let gone: Vec<Id> = board
            .all()
            .map(|(id, _)| id)
            .filter(|id| ws.find_pane(*id).is_none())
            .collect();
        for id in gone {
            board.forget(id);
        }
        board
            .all()
            .filter(|(_, a)| a.state != AgentState::Ended)
            .filter_map(|(id, _)| ws.find_pane(id))
            .map(|(project, _, pane)| {
                (pane.id, (!project.hibernated).then(|| pane.session.clone()))
            })
            .collect()
    };
    for (pane, session) in watched {
        let Some(session) = session.filter(|s| state.registry.get(s).is_some()) else {
            continue;
        };
        let holders = state.registry.holders().to_path_buf();
        let answer = tokio::task::spawn_blocking(move || {
            holder_call(&holders, &session, Msg::Info, PROBE_TIMEOUT)
        })
        .await;
        // A holder that did not answer tells nothing either way.
        let Ok(Ok(Msg::InfoReply(info))) = answer else {
            continue;
        };
        let change = state
            .agents
            .board()
            .probe(pane, info.foreground.is_some(), now());
        if change.is_some() {
            settle(state, pane, change).await;
        }
    }
}
