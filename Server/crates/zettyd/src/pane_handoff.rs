//! The agent core's restart and pane handoff, run on server panes: zettyd
//! is their host (the app is the other). Each job runs on a thread of its
//! own; its start and end reach subscribers as `AgentJob`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast;
use zetty_agent_core::accounts::{AccountList, DEFAULT_ID};
use zetty_agent_core::foreground::PaneForeground;
use zetty_agent_core::lines::brief_path;
use zetty_agent_core::pane_handoff::{
    ALREADY, HandoffMode, HandoffRequest, HandoffStart, RESTARTING, mid_turn_message,
    sweep_stale_briefs,
};
use zetty_agent_core::restart::{AgentSessionRef, PaneFacts, RestartStart};
use zetty_agent_core::seams::{CoreCtx, Event, Events, JobKind, Pane, SystemClock};
use zetty_model::Id;
use zetty_model::agents::{AgentState, Harness, harness_from_name};
use zetty_proto::{AgentJobKind, ErrorCode, JobPhase, Msg};

use crate::agents::lives_elsewhere;
use crate::api::State;
use crate::holder_pane::HolderPane;
use crate::sessions;

/// Core events, pushed to subscribers.
struct Pushes(broadcast::Sender<Msg>);

impl Events for Pushes {
    fn emit(&self, event: Event) {
        let kind = |j: JobKind| match j {
            JobKind::Restart => AgentJobKind::Restart,
            JobKind::Handoff => AgentJobKind::Handoff,
        };
        let msg = match event {
            Event::JobStarted { pane, job } => Msg::AgentJob {
                pane,
                job: kind(job),
                phase: JobPhase::Started,
                finish: None,
                message: None,
            },
            Event::JobFinished {
                pane,
                job,
                finish,
                message,
            } => Msg::AgentJob {
                pane,
                job: kind(job),
                phase: JobPhase::Finished,
                finish: serde_json::to_value(finish)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned)),
                message,
            },
            // The app's bridge only: zettyd pushes status and hibernation
            // its own way.
            Event::AgentStatus { .. } | Event::HibernationFinished { .. } => return,
        };
        let _ = self.0.send(msg);
    }
}

fn home() -> PathBuf {
    PathBuf::from(sessions::home())
}

/// The app's accounts file on this Mac (`ZettyPaths`), which wins when
/// present: the logins a pane's agent can run under are the app's.
fn app_accounts(home: &Path) -> PathBuf {
    home.join("Library/Application Support/zetty/agent-accounts.json")
}

/// What a core job needs from this host, read now: the accounts can change
/// between jobs.
pub fn ctx(state: &State) -> Arc<CoreCtx> {
    let home = home();
    let accounts = AccountList::for_this_machine(
        &app_accounts(Path::new(&sessions::app_home())),
        &state.state_root.join("accounts.json"),
        &home,
    );
    Arc::new(CoreCtx {
        clock: Arc::new(SystemClock),
        events: Arc::new(Pushes(state.agents.pushes())),
        home,
        accounts,
        // SAFETY: a signal to the agent's own process, the leader of the
        // job in front of the pane's terminal.
        kill: Arc::new(|pid| pid > 1 && unsafe { libc::kill(pid, libc::SIGTERM) } == 0),
    })
}

/// Handoff briefs older than a day go at start: a job that was waiting on
/// one when zettyd stopped is not resumed (it held its agent running).
pub fn sweep_at_start() {
    let transfers = brief_path("x", &home())
        .parent()
        .map(PathBuf::from)
        .unwrap_or_default();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    sweep_stale_briefs(&transfers, now);
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

/// The account a reported config folder belongs to: the default login for
/// none, an account's id for its folder, unknown otherwise.
fn running_account(
    config: Option<&str>,
    harness: &Harness,
    accounts: &AccountList,
) -> Option<String> {
    match config {
        None => None,
        Some("") => Some(DEFAULT_ID.to_owned()),
        Some(dir) => accounts
            .0
            .iter()
            .find(|a| &a.harness == harness && a.config_dir == std::path::Path::new(dir))
            .map(|a| a.id.clone()),
    }
}

/// A server pane's facts for a core job, and the pane itself. What is in
/// front decides the harness: a known agent there is it; the shell means
/// the agent already left, and the one the pane kept is resumed; anything
/// else, or a front that could not be read, is refused.
async fn facts(
    state: &Arc<State>,
    pane: &str,
    ctx: &CoreCtx,
) -> Result<(PaneFacts, Arc<HolderPane>), Msg> {
    let Some(id) = Id::parse(pane) else {
        return Err(error(
            ErrorCode::Unsupported,
            format!("not a pane id: {pane}"),
        ));
    };
    let ws = state.workspace.workspace();
    let Some((project, _, p)) = ws.find_pane(id) else {
        return Err(error(ErrorCode::NotFound, format!("no pane {pane}")));
    };
    if project.hibernated {
        return Err(error(
            ErrorCode::Unsupported,
            "the pane's project is hibernated",
        ));
    }
    if let Some(e) = &p.elsewhere {
        return Err(error(ErrorCode::Refused, lives_elsewhere(e)));
    }
    let handle = Arc::new(HolderPane {
        holders: state.registry.holders().to_path_buf(),
        session: p.session.clone(),
    });
    let reading = handle.clone();
    let front = tokio::task::spawn_blocking(move || reading.foreground())
        .await
        .unwrap_or(PaneForeground::Unknown);
    let board = state.agents.status_of(id);
    if front == PaneForeground::Unknown {
        return Err(error(
            ErrorCode::Unsupported,
            "cannot tell what is running in the pane; nothing was done",
        ));
    }
    Ok((
        facts_of(p, &front, board.as_ref(), &ctx.accounts, true),
        handle,
    ))
}

/// A pane's facts as a core job reads them. What is in front decides the
/// harness: a known agent there is it; the shell, when `shell_is_its_agent`
/// (a restart or handoff), means the agent already left and the one the
/// pane kept is it; otherwise, and for a front that could not be read,
/// there is none.
pub fn facts_of(
    p: &zetty_model::Pane,
    front: &PaneForeground,
    board: Option<&zetty_model::agents::PaneAgent>,
    accounts: &AccountList,
    shell_is_its_agent: bool,
) -> PaneFacts {
    let kept = p.agent.clone();
    let harness = match front {
        PaneForeground::Tool { name, .. } => harness_from_name(name),
        PaneForeground::Shell if shell_is_its_agent => kept
            .as_ref()
            .map(|a| a.harness.clone())
            .or_else(|| board.map(|b| b.harness.clone())),
        _ => None,
    };
    let session = kept
        .as_ref()
        .map(|a| AgentSessionRef {
            id: a.session.clone(),
            cwd: a.cwd.clone(),
        })
        .or_else(|| {
            let b = board?;
            Some(AgentSessionRef {
                id: b.session.clone()?,
                cwd: b.cwd.clone(),
            })
        });
    let config = kept
        .as_ref()
        .and_then(|a| a.config.clone())
        .or_else(|| board.and_then(|b| b.config.clone()));
    let running = harness
        .as_ref()
        .and_then(|h| running_account(config.as_deref(), h, accounts));
    PaneFacts {
        pane: p.id.to_string(),
        harness,
        status: board.map(|b| b.state),
        session,
        spawned_account: p.account.clone(),
        running_account: running,
        cwd: Some(p.cwd.clone()),
    }
}

/// `RestartAgent`: answered once the restart has started (or why not).
pub async fn restart(state: &Arc<State>, pane: &str, force: bool, keep_input: bool) -> Msg {
    let ctx = ctx(state);
    let (facts, handle) = match facts(state, pane, &ctx).await {
        Ok(f) => f,
        Err(e) => return e,
    };
    let short = facts.pane[..8].to_owned();
    let already = format!("the agent in pane {short} is already restarting");
    if state.agents.restarts.is_restarting(&facts.pane)
        || state.agents.handoffs.is_waiting(&facts.pane)
    {
        return error(ErrorCode::Exists, already);
    }
    let restarts = state.agents.restarts.clone();
    let id = facts.pane.clone();
    let started =
        tokio::task::spawn_blocking(move || restarts.start(facts, force, keep_input, handle, ctx))
            .await;
    match started {
        Ok(RestartStart::Started) => Msg::Restarted,
        Ok(RestartStart::Declined) => error(
            ErrorCode::Refused,
            zetty_agent_core::restart::mid_turn_message(&id),
        ),
        Ok(RestartStart::Refused(m)) if m == already => error(ErrorCode::Exists, m),
        Ok(RestartStart::Refused(m)) => error(ErrorCode::Unsupported, m),
        Err(e) => error(ErrorCode::Internal, e.to_string()),
    }
}

/// `Handoff`.
pub async fn handoff(state: &Arc<State>, msg: Msg) -> Msg {
    let Msg::Handoff {
        pane,
        to,
        asking,
        force,
        cancel,
        brief_only,
    } = msg
    else {
        return error(ErrorCode::Unsupported, "not a handoff");
    };
    if cancel {
        let id = Id::parse(&pane)
            .map(|i| i.to_string())
            .unwrap_or(pane.clone());
        return if state.agents.handoffs.cancel(&id) {
            Msg::HandoffCancelled
        } else {
            error(
                ErrorCode::NotFound,
                "no handoff is waiting on its brief in this pane",
            )
        };
    }
    let ctx = ctx(state);
    let (facts, handle) = match facts(state, &pane, &ctx).await {
        Ok(f) => f,
        Err(e) => return e,
    };
    let req = HandoffRequest {
        to,
        asking,
        force,
        mode: if brief_only {
            HandoffMode::BriefOnly
        } else {
            HandoffMode::Relaunch
        },
    };
    let handoffs = state.agents.handoffs.clone();
    let restarts = state.agents.restarts.clone();
    let id = facts.pane.clone();
    let started =
        tokio::task::spawn_blocking(move || handoffs.start(facts, req, handle, ctx, &restarts))
            .await;
    match started {
        Ok(HandoffStart::Asked(prompt)) => Msg::HandoffAsked { prompt },
        Ok(HandoffStart::Started) => Msg::HandoffStarted,
        Ok(HandoffStart::Declined) => error(ErrorCode::Refused, mid_turn_message(&id)),
        Ok(HandoffStart::Refused(m)) if m == ALREADY || m == RESTARTING => {
            error(ErrorCode::Exists, m)
        }
        Ok(HandoffStart::Refused(m)) if m.starts_with("nothing was handed off") => {
            error(ErrorCode::Refused, m)
        }
        Ok(HandoffStart::Refused(m)) if m.starts_with("no account or agent named") => {
            error(ErrorCode::NotFound, m)
        }
        Ok(HandoffStart::Refused(m)) => error(ErrorCode::Unsupported, m),
        Err(e) => error(ErrorCode::Internal, e.to_string()),
    }
}

/// A hook's report, for a handoff waiting on its brief or a new session
/// reading one.
pub fn observe(state: &State, pane: Id, harness: &Harness, s: AgentState, session: Option<&str>) {
    state
        .agents
        .handoffs
        .observe(&pane.to_string(), harness, s, session);
}
