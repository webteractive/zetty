//! Restart in place: end a pane's agent and bring the same conversation
//! back under the same login, as one flow (the app's `restartAgent`,
//! `startAgentRestart` and `relaunchAgent`). It answers at once and reports
//! the outcome through events (R1).

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use zetty_model::agents::{AgentState, Harness};

use crate::lines::{login_config_dir, resume_command, resume_login};
use crate::relaunch::{Finish, RelaunchJob, RelaunchTiming, quit_for, run_relaunch};
use crate::seams::{CoreCtx, Event, JobKind, Pane};
use crate::transcripts::latest_session;

/// A conversation as the hooks named it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSessionRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// What the host knows about a pane when a restart is asked for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaneFacts {
    pub pane: String,
    /// The harness in front of the pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<Harness>,
    /// The hook status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AgentState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<AgentSessionRef>,
    /// The account the pane's shell was spawned under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawned_account: Option<String>,
    /// The account the agent reported running as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RestartStart {
    Started,
    /// Nothing was sent; the message says why.
    Refused(String),
    /// The agent is mid-turn and the caller did not force it.
    Declined,
}

/// The app's short pane id: the first eight characters, lowercased.
pub fn short_id(pane: &str) -> String {
    pane.chars().take(8).collect::<String>().to_lowercase()
}

/// `BusyPaneGate.agentMidTurn`: a declined restart, for the CLI.
pub fn mid_turn_message(pane: &str) -> String {
    crate::busy::agent_mid_turn(&short_id(pane))
}

pub const NO_SESSION: &str = "No session to resume was found for this pane.";
pub const KEPT_INPUT: &str = "Its prompt box holds text that has not been sent, or a question \
waiting for an answer. Send or clear it, or restart with --force to discard it.";

pub(crate) fn display_name(h: &Harness) -> String {
    match h {
        Harness::Claude => "Claude".into(),
        Harness::Codex => "Codex".into(),
        Harness::Other(name) => name.clone(),
    }
}

/// What a finished relaunch tells the person; `None` when it went well.
pub fn finish_message(finish: Finish, harness: &Harness, verb: &str) -> Option<String> {
    let name = display_name(harness);
    match finish {
        Finish::Back | Finish::Cancelled => None,
        Finish::DidNotQuit | Finish::CouldNotQuit => {
            Some(format!("{name} did not quit, so nothing was {verb}."))
        }
        Finish::DidNotComeBack => Some(format!("{name} was {verb} but has not come back yet.")),
        Finish::NoLine => Some(NO_SESSION.into()),
        Finish::KeptInput => Some(KEPT_INPUT.into()),
    }
}

/// Panes with a relaunch in flight, each with its stop flag. One job per
/// pane: a second would type a second line.
#[derive(Clone, Default)]
pub struct Restarts {
    running: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

/// Takes the pane off the in-flight set however the job ends.
pub(crate) struct Claim {
    running: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    pane: String,
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.running.lock().unwrap().remove(&self.pane);
    }
}

impl Restarts {
    pub fn is_restarting(&self, pane: &str) -> bool {
        self.running.lock().unwrap().contains_key(pane)
    }

    /// Stops a pane's job at its next tick; it ends `Cancelled`.
    pub fn cancel(&self, pane: &str) {
        if let Some(flag) = self.running.lock().unwrap().get(pane) {
            flag.store(true, Ordering::SeqCst);
        }
    }

    /// Stops every running job at its next tick (a host closing).
    pub fn cancel_all(&self) {
        for flag in self.running.lock().unwrap().values() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    /// Takes the pane for a job, or `None` when one already runs there.
    pub(crate) fn claim(&self, pane: &str) -> Option<(Claim, Arc<AtomicBool>)> {
        let mut running = self.running.lock().unwrap();
        if running.contains_key(pane) {
            return None;
        }
        let flag = Arc::new(AtomicBool::new(false));
        running.insert(pane.to_owned(), flag.clone());
        Some((
            Claim {
                running: self.running.clone(),
                pane: pane.to_owned(),
            },
            flag,
        ))
    }

    /// Checks, then runs the relaunch on a thread of its own; returns at
    /// once. `keeping_input` refuses a box that holds a draft or a question.
    pub fn start(
        &self,
        facts: PaneFacts,
        force: bool,
        keeping_input: bool,
        pane: Arc<dyn Pane>,
        ctx: Arc<CoreCtx>,
    ) -> RestartStart {
        let short = short_id(&facts.pane);
        if self.is_restarting(&facts.pane) {
            return RestartStart::Refused(format!(
                "the agent in pane {short} is already restarting"
            ));
        }
        let Some(harness) = facts.harness.clone().filter(|h| quit_for(h).is_some()) else {
            return RestartStart::Refused(format!("pane {short} is not running Claude or Codex"));
        };
        // The way back is settled before the way out is taken: a harness
        // may clear its hook state as it exits.
        let Some(line) = resume_line(&facts, &harness, &ctx) else {
            return RestartStart::Refused(NO_SESSION.into());
        };
        if facts.status == Some(AgentState::Running) && !force {
            return RestartStart::Declined;
        }
        let Some((claim, cancelled)) = self.claim(&facts.pane) else {
            return RestartStart::Refused(format!(
                "the agent in pane {short} is already restarting"
            ));
        };
        ctx.events.emit(Event::JobStarted {
            pane: facts.pane.clone(),
            job: JobKind::Restart,
        });
        std::thread::spawn(move || {
            let _claim = claim;
            let finish = run_relaunch(
                RelaunchJob {
                    pane: pane.as_ref(),
                    clock: ctx.clock.as_ref(),
                    old: harness.clone(),
                    returning: harness.clone(),
                    line: Some(line),
                    find_line: None,
                    marker: "resume".into(),
                    keeping_input,
                    cancelled: &cancelled,
                    kill: ctx.kill.as_ref(),
                },
                &RelaunchTiming::default(),
            );
            ctx.events.emit(Event::JobFinished {
                pane: facts.pane.clone(),
                job: JobKind::Restart,
                finish,
                message: finish_message(finish, &harness, "resumed"),
            });
        });
        RestartStart::Started
    }
}

/// The line that brings the conversation back: from the hooks' session,
/// else the newest one the harness's store holds for the pane's folder
/// (R8), typed under the login the agent was running as (R10).
fn resume_line(facts: &PaneFacts, harness: &Harness, ctx: &CoreCtx) -> Option<String> {
    let running = facts.running_account.as_deref();
    let spawned = facts.spawned_account.as_deref();
    let login = resume_login(harness, running, spawned, &ctx.accounts);
    let (id, cwd) = match &facts.session {
        Some(s) => (s.id.clone(), s.cwd.clone().or_else(|| facts.cwd.clone())),
        None => {
            let cwd = facts.cwd.clone()?;
            let config = login_config_dir(harness, running, spawned, &ctx.accounts);
            let id = latest_session(
                &ctx.home,
                harness,
                &cwd,
                config.as_deref(),
                &BTreeSet::new(),
            )?;
            (id, Some(cwd))
        }
    };
    resume_command(harness, &id, cwd.as_deref(), &login)
}
