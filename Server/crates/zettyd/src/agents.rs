//! The agent in each pane, as the server sees it: hook reports come in,
//! probes of each pane's foreground program confirm the agent is still
//! there, and status changes go out to subscribers. The conversation (what
//! resuming needs) is saved with the workspace, only when it changes.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast;
use zetty_model::agents::{
    AgentBoard, AgentInfo, AgentReport, AgentState, ApplyResult, Harness, PaneAgent, ReportSource,
    StatusChange,
};
use zetty_model::{Edit, Id};
use zetty_proto::local::socket_path;
use zetty_proto::{ErrorCode, Frame, Msg, SessionInfo};

use crate::api::State;
use crate::client::Conn;
use crate::holder_pane::HolderPane;
use crate::recovery;
use crate::registry::holder_call;
use zetty_agent_core::foreground::PaneForeground;
use zetty_agent_core::seams::Pane;

/// How often each pane with an agent is probed (the app's tick).
/// `ZETTY_PROBE_SECS` overrides it.
pub const PROBE_EVERY: Duration = Duration::from_secs(2);
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);

pub struct Agents {
    board: Mutex<AgentBoard>,
    /// What subscribers are pushed: `AgentStatus` and `AgentAttention`.
    changes: broadcast::Sender<Msg>,
    /// Panes whose agent reported its own end, and how many probes in a row
    /// have since seen the shell in front. The saved conversation is
    /// forgotten only once the probe confirms it: a shutdown's SIGTERM runs
    /// Claude's SessionEnd hook too, and that conversation must resume.
    ending: Mutex<HashMap<Id, u32>>,
    /// Panes with a restart under way: one at a time, or two resume lines.
    restarting: Mutex<HashSet<Id>>,
}

impl Default for Agents {
    fn default() -> Agents {
        Agents {
            board: Mutex::new(AgentBoard::default()),
            changes: broadcast::channel(256).0,
            ending: Mutex::new(HashMap::new()),
            restarting: Mutex::new(HashSet::new()),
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
    }
}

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

/// Whether a program named `name` is the harness `h`: its own name, or its
/// script's (`codex.js`).
fn is_harness(name: &str, harness: &str) -> bool {
    name == harness
        || name
            .strip_prefix(harness)
            .is_some_and(|rest| rest.starts_with('.'))
}

impl Agents {
    fn board(&self) -> MutexGuard<'_, AgentBoard> {
        locked(&self.board)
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

/// How long an agent gets to quit before a restart gives up: inside a
/// client's default reply timeout (`client::DEFAULT_TIMEOUT`), so the
/// refusal reaches it.
pub const QUIT_WITHIN: Duration = Duration::from_secs(8);

/// How a harness is made to quit inside its pane, keeping the session.
enum Quit {
    /// SIGTERM to the agent's own process (Claude quits as on `/exit`).
    Terminate,
    /// Keys typed into its input box, each a write of its own (Codex reads
    /// a quit line and its Enter sent together as a paste, and keeps it).
    Typed(&'static [&'static str]),
}

/// The pause between the keys of a typed quit: the app's `enterDelay`.
const KEY_GAP: Duration = Duration::from_millis(300);

/// Ends the pane's place in `Agents::restarting` however a restart ends.
struct RestartGuard<'a> {
    agents: &'a Agents,
    pane: Id,
}

impl Drop for RestartGuard<'_> {
    fn drop(&mut self) {
        locked(&self.agents.restarting).remove(&self.pane);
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

/// Quits the pane's agent, waits for the shell to be back in front, and
/// types the line that resumes the same conversation. Nothing is done
/// unless the program in front is that agent, and nothing typed if it does
/// not quit; one restart per pane at a time.
pub async fn restart(state: &Arc<State>, pane: &str, force: bool) -> Msg {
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
    if let Some(e) = &p.elsewhere {
        return error(ErrorCode::Refused, lives_elsewhere(e));
    }
    let Some(agent) = &p.agent else {
        return error(
            ErrorCode::Unsupported,
            "no agent conversation to resume in this pane",
        );
    };
    if !force
        && matches!(
            state.agents.state_of(pane),
            Some(AgentState::Running | AgentState::NeedsAttention)
        )
    {
        return error(
            ErrorCode::Refused,
            format!(
                "the agent in pane {} is running a turn — pass --force to restart it anyway",
                &pane.to_string()[..8]
            ),
        );
    }
    let quit = match agent.harness {
        Harness::Claude => Quit::Terminate,
        Harness::Codex => Quit::Typed(&["\u{15}", "/quit", "\r"]),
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
    if !locked(&state.agents.restarting).insert(pane) {
        return error(ErrorCode::Exists, "this pane's agent is already restarting");
    }
    let _guard = RestartGuard {
        agents: &state.agents,
        pane,
    };
    let harness = agent.harness.clone();
    let (holders, session) = (state.registry.holders().to_path_buf(), p.session.clone());
    let job = move || restart_in(&holders, &session, &harness, &quit, &line);
    match tokio::task::spawn_blocking(job).await {
        Ok(Ok(())) => Msg::Restarted,
        Ok(Err(e)) => error(ErrorCode::Internal, e),
        Err(e) => error(ErrorCode::Internal, e.to_string()),
    }
}

fn restart_in(
    holders: &Path,
    session: &str,
    harness: &Harness,
    quit: &Quit,
    line: &str,
) -> Result<(), String> {
    let started = Instant::now();
    let harness = String::from(harness.clone());
    let info = |what: &str| match holder_call(holders, session, Msg::Info, PROBE_TIMEOUT) {
        Ok(Msg::InfoReply(i)) => Ok(i),
        Ok(other) => Err(format!("{what}: unexpected answer {other:?}")),
        Err(e) => Err(format!("{what}: {e}")),
    };
    let type_in = |text: &str| -> Result<(), String> {
        let mut conn = Conn::to_holder(&socket_path(holders, session), "zettyd", PROBE_TIMEOUT)
            .map_err(|e| e.to_string())?;
        conn.send(&Frame::Input(text.as_bytes().to_vec()))
            .map_err(|e| e.to_string())
    };
    let now = info("the session did not answer")?;
    match front(&now) {
        Front::Shell => {} // already gone: only the resume is left
        Front::Unknown => {
            return Err("cannot tell what is running in the pane; nothing was done".into());
        }
        Front::Program(name) => {
            if !name.as_deref().is_some_and(|n| is_harness(n, &harness)) {
                let what = name.unwrap_or_else(|| "a program it cannot name".into());
                return Err(format!(
                    "{what} is in front, not {harness}; nothing was done"
                ));
            }
            match quit {
                Quit::Terminate => {
                    let Some(pg) = now.foreground_pgid.filter(|&pg| pg > 1) else {
                        return Err("could not tell which process is the agent".into());
                    };
                    // SAFETY: a signal to the agent's own process, the leader
                    // of the job in front of the pane's terminal.
                    unsafe { libc::kill(pg, libc::SIGTERM) };
                }
                Quit::Typed(keys) => {
                    for (i, key) in keys.iter().enumerate() {
                        if i > 0 {
                            std::thread::sleep(KEY_GAP);
                        }
                        type_in(key)?;
                    }
                }
            }
            // Counted from the request, so the answer beats the client's
            // reply timeout.
            let deadline = started + QUIT_WITHIN;
            while front(&*info("the session stopped answering")?) != Front::Shell {
                if Instant::now() > deadline {
                    return Err(match quit {
                        Quit::Terminate => "the agent did not quit; nothing was typed".into(),
                        Quit::Typed(_) => format!(
                            "{harness} did not quit; its quit line was typed and may still be in its box"
                        ),
                    });
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    type_in(&format!("{}{line}\r", crate::recovery::CLEAR_LINE))
}
