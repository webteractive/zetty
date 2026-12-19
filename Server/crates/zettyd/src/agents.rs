//! The agent in each pane, as the server sees it: hook reports come in,
//! probes of each pane's foreground program confirm the agent is still
//! there, and status changes go out to subscribers. The conversation (what
//! resuming needs) is saved with the workspace, only when it changes.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast;
use zetty_model::agents::{AgentBoard, AgentReport, AgentState, Harness, StatusChange};
use zetty_model::{Edit, Id};
use zetty_proto::local::socket_path;
use zetty_proto::{ErrorCode, Frame, Msg};

use crate::api::State;
use crate::client::Conn;
use crate::recovery;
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

/// How long an agent gets to quit before a restart gives up: inside a
/// client's default reply timeout (`client::DEFAULT_TIMEOUT`), so the
/// refusal reaches it.
pub const QUIT_WITHIN: Duration = Duration::from_secs(8);

/// How a harness is made to quit inside its pane, keeping the session.
enum Quit {
    /// SIGTERM to the agent's own process (Claude quits as on `/exit`).
    Terminate,
    /// Typed into its input box, cleared first (Codex has no clean signal).
    Typed(&'static str),
}

/// Quits the pane's agent, waits for the shell to be back in front, and
/// types the line that resumes the same conversation. Nothing is typed if
/// the agent does not quit.
pub async fn restart(state: &Arc<State>, pane: &str) -> Msg {
    let Ok(pane) = serde_json::from_value::<Id>(serde_json::Value::String(pane.to_owned())) else {
        return error(ErrorCode::Unsupported, format!("not a pane id: {pane}"));
    };
    let ws = state.workspace.workspace();
    let Some((project, _, p)) = ws.find_pane(pane) else {
        return error(ErrorCode::NotFound, format!("no pane {pane}"));
    };
    if project.hibernated {
        return error(ErrorCode::Unsupported, "the pane's project is hibernated");
    }
    let Some(agent) = &p.agent else {
        return error(
            ErrorCode::Unsupported,
            "no agent conversation to resume in this pane",
        );
    };
    let quit = match agent.harness {
        Harness::Claude => Quit::Terminate,
        Harness::Codex => Quit::Typed("\u{15}/quit\r"),
        Harness::Other(ref h) => {
            return error(ErrorCode::Unsupported, format!("{h} cannot be restarted"));
        }
    };
    let Some(line) = recovery::resume_for(p, &state.workspace.accounts().all()) else {
        return error(
            ErrorCode::Unsupported,
            "this conversation cannot be resumed safely",
        );
    };
    let (holders, session) = (state.registry.holders().to_path_buf(), p.session.clone());
    match tokio::task::spawn_blocking(move || restart_in(&holders, &session, &quit, &line)).await {
        Ok(Ok(())) => Msg::Restarted,
        Ok(Err(e)) => error(ErrorCode::Internal, e),
        Err(e) => error(ErrorCode::Internal, e.to_string()),
    }
}

fn restart_in(holders: &Path, session: &str, quit: &Quit, line: &str) -> Result<(), String> {
    let info = |what: &str| match holder_call(holders, session, Msg::Info, PROBE_TIMEOUT) {
        Ok(Msg::InfoReply(i)) => Ok(i),
        Ok(other) => Err(format!("{what}: unexpected answer {other:?}")),
        Err(e) => Err(format!("{what}: {e}")),
    };
    let type_in = |text: &str| -> Result<(), String> {
        let mut conn =
            Conn::connect_within(&socket_path(holders, session), "zettyd", PROBE_TIMEOUT)
                .map_err(|e| e.to_string())?;
        conn.send(&Frame::Input(text.as_bytes().to_vec()))
            .map_err(|e| e.to_string())
    };
    let now = info("the session did not answer")?;
    if now.foreground.is_some() {
        match quit {
            Quit::Terminate => {
                let Some(pg) = now
                    .foreground_pgid
                    .filter(|&pg| pg > 1 && pg != now.child_pid)
                else {
                    return Err("could not tell which process is the agent".into());
                };
                // SAFETY: a signal to the agent's own process, the leader
                // of the job in front of the pane's terminal.
                unsafe { libc::kill(pg, libc::SIGTERM) };
            }
            Quit::Typed(text) => type_in(text)?,
        }
        let deadline = Instant::now() + QUIT_WITHIN;
        while info("the session stopped answering")?.foreground.is_some() {
            if Instant::now() > deadline {
                return Err("the agent did not quit; nothing was typed".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    type_in(&format!("{line}\r"))
}
