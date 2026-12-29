//! The app's way into the core: requests and replies in JSON, and a host
//! that answers for its zmx panes. `zetty-client` carries it behind
//! `zcore_*`; every message has a sample in `samples/`, which the app's
//! Swift tests read too.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use zetty_model::Id;
use zetty_model::agents::{
    AgentBoard, AgentInfo, AgentReport, AgentState, ApplyResult, Harness, PaneAgent,
};

use crate::accounts::{AccountList, TargetEntry, targets};
use crate::auto_hibernate::{
    AutoPass, PaneRest, ProjectUse, needs_prompt_box, note_input, should_hibernate,
};
use crate::busy::{BusyPane, hands_off_quietly};
use crate::foreground::{PaneForeground, ProcessTable};
use crate::hibernate::{
    Compactor, EXIT_INPUT, HibernateKind, HibernatePane, HibernationRun, RunOutcome, SelfAnswer,
    capture_records, codex_panes, save_put_away, stop_codex_terminals, teardown_plan,
};
use crate::lines::{WakeChoice, login_config_dir, resume_login};
use crate::pane_handoff::{
    HandoffMode, HandoffRequest, HandoffStart, Handoffs, sweep_stale_briefs,
};
use crate::records::{HandoffRecord, RecordStore};
use crate::restart::{PaneFacts, RestartStart, Restarts, short_id};
use crate::seams::{CoreCtx, Event, Events, Pane, SystemClock};
use crate::transcripts::{conversation_exists, modification_date};
use crate::wake::{
    OnePaneWake, PaneStart, WakeLine, apply_wake, consumes_on_event, plan_one_pane, plan_pane,
    waiting_handoffs,
};

/// Where the core keeps and reads its files.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CoreConfig {
    /// The home the harnesses keep their stores under.
    pub home: PathBuf,
    /// The app's handoff records, one file per pane.
    pub handoffs_dir: PathBuf,
    /// Handoff briefs (`~/.zetty/transfers`).
    pub transfers_dir: PathBuf,
    /// The app's `agent-accounts.json`.
    pub app_accounts: PathBuf,
    /// zettyd's `accounts.json`, read when the app has none.
    pub server_accounts: PathBuf,
    /// The config file, when not where `ZETTY_CONFIG_FILE` or the XDG
    /// folders put it (the config core's; this core ignores it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_file: Option<PathBuf>,
    /// The app's support folder, when not the usual one (the config core's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_support: Option<PathBuf>,
}

/// One pane's probe: its shell's pid, none when it is not running.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub pane: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_pid: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BusyAsk {
    pub pane: String,
    pub session_pid: i32,
}

/// `pane_handoff::HandoffRequest`, as JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HandoffAsk {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default)]
    pub asking: bool,
    #[serde(default)]
    pub force: bool,
    pub mode: HandoffMode,
}

/// A pane of a project being hibernated.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HibernateAsk {
    pub facts: PaneFacts,
    /// Its zmx session.
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity: Option<f64>,
}

/// A pane a `hibernate-after` pass reads (`ReadRests`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RestAsk {
    pub facts: PaneFacts,
    /// Its zmx session.
    pub session: String,
}

/// A session being ended (`Teardown`), with its pane's hook state: an
/// agent running or waiting on the person is never typed `exit` into.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeardownAsk {
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AgentState>,
}

/// A pane of a project being woken, and the account its shell runs as.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WakeAsk {
    pub pane: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawned_account: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CoreRequest {
    /// A hook or mod report for the board (`report` is an `AgentReport`
    /// whose pane may be the app's UUID).
    ApplyReport {
        report: serde_json::Value,
        #[serde(default)]
        replay: bool,
    },
    ObserveForeground {
        readings: Vec<Reading>,
        at: f64,
    },
    Busy {
        panes: Vec<BusyAsk>,
        #[serde(default)]
        hibernating: bool,
    },
    Restart {
        facts: PaneFacts,
        session: String,
        #[serde(default)]
        force: bool,
        #[serde(default)]
        keeping_input: bool,
    },
    Handoff {
        facts: PaneFacts,
        session: String,
        request: HandoffAsk,
    },
    CancelHandoff {
        pane: String,
    },
    /// A hook event, for a handoff waiting on its brief or its new session.
    ObserveHook {
        pane: String,
        harness: Harness,
        state: AgentState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    Targets,
    SweepBriefs,
    Hibernate {
        project: String,
        kind: HibernateKind,
        panes: Vec<HibernateAsk>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asker: Option<String>,
    },
    CancelHibernate {
        project: String,
    },
    HibernationState {
        project: String,
    },
    /// Each pane's line for a whole-layout wake (none: as its record says).
    PlanWake {
        project: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        choice: Option<WakeChoice>,
        panes: Vec<WakeAsk>,
    },
    /// A wake as one pane: `start` is `handoff:<pane>`, `fresh:<harness>`
    /// or `shell`.
    PlanPaneWake {
        project: String,
        panes: Vec<WakeAsk>,
        start: String,
        keep_pane: String,
    },
    /// A live hook event (not `replay`) named a woken pane: its record is
    /// spent once its agent is back.
    ConsumeOnEvent {
        pane: String,
        #[serde(default)]
        replay: bool,
    },
    AutoCandidates {
        after: f64,
        projects: Vec<ProjectUse>,
    },
    ShouldHibernate {
        project: ProjectUse,
        panes: Vec<PaneRest>,
        after: f64,
    },
    NoteInput {
        project: ProjectUse,
    },
    Records {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
    },
    DeleteRecord {
        pane: String,
    },
    /// These panes' wake lines were never typed (their tab was not opened
    /// before the project was put away again): each handoff is waiting to
    /// be picked again, not on its way back. Answered with `Done`.
    UnmarkWake {
        panes: Vec<String>,
    },
    /// The board forgets every pane but these (closed panes, hibernated
    /// projects). Answered with `Done`.
    Prune {
        keeping: Vec<String>,
    },
    /// A finish seen outside the reports (a terminal notification or a
    /// bell): answered with `FinishNoted`.
    NoteFinished {
        pane: String,
        at: f64,
    },
    /// Each pane as a `hibernate-after` pass needs it (zettyd's `rest`):
    /// what is in front, whether it has work of its own running, when its
    /// conversation was last written, and its box when that could change
    /// the answer. Answered `Rests`, in order. Blocking.
    ReadRests {
        panes: Vec<RestAsk>,
    },
    /// Readies sessions to be ended: every Codex among them is told to stop
    /// what it has running (its commands run under a shared daemon that
    /// ending the session does not reach), and with `exits` each shell at
    /// rest is typed `exit`. `together` stops the Codexes at once (the
    /// quit, which waits on it). Answered `Teardown`; the host waits for
    /// the `exit` sessions to go and kills what is left. Blocking.
    Teardown {
        panes: Vec<TeardownAsk>,
        #[serde(default)]
        exits: bool,
        #[serde(default)]
        together: bool,
    },
    /// Whether `harness`'s prompt box in the session is empty: the ⟳
    /// restart asks before it discards a draft or a question.
    BoxEmpty {
        session: String,
        harness: Harness,
    },
}

/// A pane's status after a report or a probe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusMove {
    pub pane: String,
    pub accepted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<AgentState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<AgentState>,
    pub raised_attention: bool,
    pub finished: bool,
    /// The pane's agent as the board now shows it; none once it is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<PaneAgent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    pub pane: String,
    pub reason: String,
}

/// A woken pane's line, and the harness its record names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlannedLine {
    pub pane: String,
    pub harness: Harness,
    pub line: WakeLine,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CoreReply {
    Done,
    Applied {
        accepted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous: Option<AgentState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<AgentState>,
        raised_attention: bool,
        finished: bool,
        /// The pane's agent as the board now shows it; none once it is gone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<PaneAgent>,
    },
    Observed {
        changes: Vec<StatusMove>,
    },
    BusyPanes {
        busy: Vec<BusyPane>,
    },
    Started,
    /// The prompt the asking agent submits itself.
    Asked {
        prompt: String,
    },
    Refused {
        message: String,
    },
    /// Mid-turn, and the caller did not force it.
    Declined,
    Cancelled {
        was_running: bool,
    },
    Targets {
        targets: Vec<TargetEntry>,
    },
    /// The asking agent compacts its own conversation (`compact_self`).
    Hibernating {
        compact_self: bool,
    },
    HibernationState {
        running: bool,
        writing: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<Failure>,
    },
    WakeLines {
        lines: Vec<PlannedLine>,
    },
    PaneWake {
        wake: OnePaneWake,
    },
    Consumed {
        spent: bool,
    },
    Candidates {
        projects: Vec<String>,
    },
    Decision {
        hibernate: bool,
    },
    /// Post the finished banner (`post`), or one was posted for this
    /// finish already.
    FinishNoted {
        post: bool,
    },
    /// The box is empty; an unreadable screen reads as empty, as nothing
    /// there can be shown to be lost, and says so (`unread`) for a caller
    /// that must wait rather than assume.
    Box {
        empty: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unread: bool,
    },
    Rests {
        rests: Vec<PaneRest>,
    },
    /// The sessions typed `exit`, and every session asked about.
    Teardown {
        exit: Vec<String>,
        all: Vec<String>,
    },
    /// The project as typing left it; `cancelled` when a hibernate of it
    /// was called off.
    Noted {
        project: ProjectUse,
        cancelled: bool,
    },
    Records {
        records: Vec<HandoffRecord>,
    },
    Error {
        message: String,
    },
}

/// What the core asks of the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostRequest {
    /// `ps -axo` with `foreground::PS_FORMAT`.
    ProcessTable,
    /// The pid of the shell running in a session.
    SessionPid { session: String },
    /// The session's screen and recent history, styles included.
    Screen { session: String },
    /// Bytes to type into the session.
    Send { session: String, text: String },
    /// SIGTERM to a process.
    Kill { pid: i32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostReply {
    Ps {
        output: String,
    },
    Pid {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pid: Option<i32>,
    },
    Screen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vt: Option<String>,
    },
    Sent {
        ok: bool,
    },
    Killed {
        ok: bool,
    },
}

/// The app, answering for its panes. `None` when it could not.
pub trait Host: Send + Sync {
    fn call(&self, request: &HostRequest) -> Option<HostReply>;
}

/// A zmx session, read and typed into through the host.
struct HostPane {
    host: Arc<dyn Host>,
    session: String,
}

fn table(host: &dyn Host) -> Option<ProcessTable> {
    match host.call(&HostRequest::ProcessTable)? {
        HostReply::Ps { output } => Some(ProcessTable::parse(&output)),
        _ => None,
    }
}

impl HostPane {
    fn pid(&self) -> Option<i32> {
        match self.host.call(&HostRequest::SessionPid {
            session: self.session.clone(),
        })? {
            HostReply::Pid { pid } => pid,
            _ => None,
        }
    }
}

impl Pane for HostPane {
    fn screen(&self) -> io::Result<String> {
        match self.host.call(&HostRequest::Screen {
            session: self.session.clone(),
        }) {
            Some(HostReply::Screen { vt: Some(vt) }) => Ok(vt),
            _ => Err(io::Error::other("the screen could not be read")),
        }
    }

    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        match self.host.call(&HostRequest::Send {
            session: self.session.clone(),
            text: String::from_utf8_lossy(bytes).into_owned(),
        }) {
            Some(HostReply::Sent { ok: true }) => Ok(()),
            _ => Err(io::Error::other("the text could not be sent")),
        }
    }

    fn foreground(&self) -> PaneForeground {
        match (self.pid(), table(self.host.as_ref())) {
            (Some(pid), Some(t)) => t.foreground(pid),
            _ => PaneForeground::Unknown,
        }
    }

    fn detached_work(&self) -> bool {
        match (self.pid(), table(self.host.as_ref())) {
            (Some(pid), Some(t)) => t.detached_work(pid),
            _ => false,
        }
    }
}

/// The board keys panes by the model's id: the app's UUID without its
/// hyphens, lowercased.
fn pane_id(pane: &str) -> Option<Id> {
    Id::parse(&pane.replace('-', "").to_ascii_lowercase())
}

fn status_move(pane: &str, r: &ApplyResult, agent: Option<PaneAgent>) -> StatusMove {
    StatusMove {
        pane: pane.to_owned(),
        accepted: r.accepted,
        previous: r.previous,
        state: r.state,
        raised_attention: r.raised_attention,
        finished: r.finished,
        agent,
    }
}

fn status_event(m: &StatusMove) -> Option<Event> {
    (m.previous != m.state || m.raised_attention || m.finished).then(|| Event::AgentStatus {
        pane: m.pane.clone(),
        previous: m.previous,
        state: m.state,
        raised_attention: m.raised_attention,
        finished: m.finished,
        agent: m.agent.clone(),
    })
}

fn error(message: impl Into<String>) -> CoreReply {
    CoreReply::Error {
        message: message.into(),
    }
}

/// The handoff picked by `r`: its pane id, or a unique prefix of 8 or more.
fn picked<'a>(waiting: &'a [HandoffRecord], r: &str) -> Option<&'a HandoffRecord> {
    let r = r.to_ascii_lowercase();
    let mut found = waiting.iter().filter(|w| {
        let id = w.surface.to_ascii_lowercase();
        id == r || (r.len() >= 8 && id.starts_with(&r))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The agent core for the app's panes.
pub struct Core {
    host: Arc<dyn Host>,
    ctx: Arc<CoreCtx>,
    board: Mutex<AgentBoard>,
    restarts: Restarts,
    handoffs: Handoffs,
    compactor: Compactor,
    records: RecordStore,
    runs: Arc<Mutex<HashMap<String, HibernationRun>>>,
    transfers: PathBuf,
    /// Held while Codexes are told to stop one at a time.
    codex_stop: Mutex<()>,
}

impl Core {
    pub fn open(config: CoreConfig, host: Arc<dyn Host>, events: Arc<dyn Events>) -> Core {
        let accounts = AccountList::for_this_machine(
            &config.app_accounts,
            &config.server_accounts,
            &config.home,
        );
        let killer = host.clone();
        let ctx = Arc::new(CoreCtx {
            clock: Arc::new(SystemClock),
            events,
            home: config.home,
            accounts,
            kill: Arc::new(move |pid| {
                matches!(
                    killer.call(&HostRequest::Kill { pid }),
                    Some(HostReply::Killed { ok: true })
                )
            }),
        });
        Core {
            host,
            ctx,
            board: Mutex::new(AgentBoard::default()),
            restarts: Restarts::default(),
            handoffs: Handoffs::default(),
            compactor: Compactor::default(),
            records: RecordStore {
                dir: config.handoffs_dir,
            },
            runs: Arc::new(Mutex::new(HashMap::new())),
            transfers: config.transfers_dir,
            codex_stop: Mutex::new(()),
        }
    }

    /// Stops every job it runs, at their next tick.
    pub fn shutdown(&self) {
        self.restarts.cancel_all();
        self.handoffs.cancel_all();
        let runs: Vec<HibernationRun> = self.runs.lock().unwrap().values().cloned().collect();
        for run in runs {
            run.cancel("the app is closing");
        }
    }

    fn pane(&self, session: String) -> Arc<dyn Pane> {
        Arc::new(HostPane {
            host: self.host.clone(),
            session,
        })
    }

    fn now(&self) -> f64 {
        self.ctx.clock.now()
    }

    fn model_accounts(&self) -> Vec<zetty_model::accounts::Account> {
        self.ctx
            .accounts
            .0
            .iter()
            .map(|a| zetty_model::accounts::Account {
                id: a.id.clone(),
                harness: a.harness.clone(),
                name: a.name.clone(),
                config_dir: a.config_dir.to_string_lossy().into_owned(),
            })
            .collect()
    }

    pub fn call(&self, request: CoreRequest) -> CoreReply {
        match request {
            CoreRequest::ApplyReport { report, replay } => self.apply_report(report, replay),
            CoreRequest::ObserveForeground { readings, at } => self.observe(readings, at),
            CoreRequest::Busy { panes, hibernating } => self.busy(panes, hibernating),
            CoreRequest::Restart {
                facts,
                session,
                force,
                keeping_input,
            } => {
                let pane = self.pane(session);
                match self
                    .restarts
                    .start(facts, force, keeping_input, pane, self.ctx.clone())
                {
                    RestartStart::Started => CoreReply::Started,
                    RestartStart::Refused(message) => CoreReply::Refused { message },
                    RestartStart::Declined => CoreReply::Declined,
                }
            }
            CoreRequest::Handoff {
                facts,
                session,
                request,
            } => {
                let req = HandoffRequest {
                    to: request.to,
                    asking: request.asking,
                    force: request.force,
                    mode: request.mode,
                };
                let pane = self.pane(session);
                match self
                    .handoffs
                    .start(facts, req, pane, self.ctx.clone(), &self.restarts)
                {
                    HandoffStart::Asked(prompt) => CoreReply::Asked { prompt },
                    HandoffStart::Started => CoreReply::Started,
                    HandoffStart::Refused(message) => CoreReply::Refused { message },
                    HandoffStart::Declined => CoreReply::Declined,
                }
            }
            CoreRequest::CancelHandoff { pane } => CoreReply::Cancelled {
                was_running: self.handoffs.cancel(&pane),
            },
            CoreRequest::ObserveHook {
                pane,
                harness,
                state,
                session,
            } => {
                self.handoffs
                    .observe(&pane, &harness, state, session.as_deref());
                CoreReply::Done
            }
            CoreRequest::Targets => CoreReply::Targets {
                targets: targets(&self.ctx.accounts),
            },
            CoreRequest::SweepBriefs => {
                sweep_stale_briefs(&self.transfers, self.now());
                CoreReply::Done
            }
            CoreRequest::Hibernate {
                project,
                kind,
                panes,
                asker,
            } => self.hibernate(project, kind, panes, asker),
            CoreRequest::CancelHibernate { project } => {
                let run = self.runs.lock().unwrap().get(&project).cloned();
                if let Some(run) = &run {
                    run.cancel("asked");
                }
                CoreReply::Cancelled {
                    was_running: run.is_some(),
                }
            }
            CoreRequest::HibernationState { project } => {
                match self.runs.lock().unwrap().get(&project) {
                    Some(run) => CoreReply::HibernationState {
                        running: true,
                        writing: run.writing(),
                        failure: run.failure().map(|(pane, reason)| Failure { pane, reason }),
                    },
                    None => CoreReply::HibernationState {
                        running: false,
                        writing: Vec::new(),
                        failure: None,
                    },
                }
            }
            CoreRequest::PlanWake {
                project: _,
                choice,
                panes,
            } => self.plan_wake(choice, panes),
            CoreRequest::PlanPaneWake {
                project,
                panes,
                start,
                keep_pane,
            } => self.plan_pane_wake(&project, &panes, &start, &keep_pane),
            CoreRequest::ConsumeOnEvent { pane, replay } => {
                let waking = self.records.load(&pane).is_some_and(|r| r.wake.is_some());
                let spent = consumes_on_event(waking, replay);
                if spent {
                    self.records.remove(&pane);
                }
                CoreReply::Consumed { spent }
            }
            CoreRequest::AutoCandidates { after, projects } => {
                let pass = AutoPass {
                    after,
                    project_count: projects.len(),
                };
                CoreReply::Candidates {
                    projects: pass.candidates(&projects, self.now()),
                }
            }
            CoreRequest::ShouldHibernate {
                project,
                panes,
                after,
            } => CoreReply::Decision {
                hibernate: should_hibernate(&project, &panes, after, self.now()),
            },
            CoreRequest::NoteInput { mut project } => {
                let preparing = note_input(&mut project, self.now());
                let run = preparing
                    .then(|| self.runs.lock().unwrap().get(&project.id).cloned())
                    .flatten();
                if let Some(run) = &run {
                    run.cancel("typed into");
                }
                CoreReply::Noted {
                    project,
                    cancelled: run.is_some(),
                }
            }
            CoreRequest::Records { project } => CoreReply::Records {
                records: self
                    .records
                    .all()
                    .into_iter()
                    .filter(|r| project.is_none() || r.project == project)
                    .collect(),
            },
            CoreRequest::Prune { keeping } => {
                let keeping: BTreeSet<Id> = keeping.iter().filter_map(|p| pane_id(p)).collect();
                self.board.lock().unwrap().prune(&keeping);
                CoreReply::Done
            }
            CoreRequest::BoxEmpty { session, harness } => match self.pane(session).screen() {
                Ok(vt) => CoreReply::Box {
                    empty: zetty_model::prompt_box::box_is_empty(&vt, &harness),
                    unread: false,
                },
                Err(_) => CoreReply::Box {
                    empty: true,
                    unread: true,
                },
            },
            CoreRequest::ReadRests { panes } => CoreReply::Rests {
                rests: panes.iter().map(|a| self.rest(a)).collect(),
            },
            CoreRequest::Teardown {
                panes,
                exits,
                together,
            } => self.teardown(&panes, exits, together),
            CoreRequest::NoteFinished { pane, at } => match pane_id(&pane) {
                Some(id) => CoreReply::FinishNoted {
                    post: self.board.lock().unwrap().note_finished(id, at),
                },
                None => error(format!("not a pane id: {pane:?}")),
            },
            CoreRequest::UnmarkWake { panes } => {
                for pane in panes {
                    if let Some(mut r) = self.records.load(&pane).filter(|r| r.wake.is_some()) {
                        r.wake = None;
                        let _ = self.records.save(&r);
                    }
                }
                CoreReply::Done
            }
            CoreRequest::DeleteRecord { pane } => {
                self.records.remove(&pane);
                CoreReply::Done
            }
        }
    }

    fn apply_report(&self, mut report: serde_json::Value, replay: bool) -> CoreReply {
        let Some(pane) = report["pane"].as_str().map(str::to_owned) else {
            return error("the report names no pane");
        };
        let Some(id) = pane_id(&pane) else {
            return error(format!("not a pane id: {pane:?}"));
        };
        report["pane"] = serde_json::Value::String(id.to_string());
        let report: AgentReport = match serde_json::from_value(report) {
            Ok(r) => r,
            Err(e) => return error(format!("not a report: {e}")),
        };
        let now = self.now();
        let (result, agent) = {
            let mut board = self.board.lock().unwrap();
            let pane = report.pane;
            let result = board.apply(report, replay, now);
            (result, board.status(pane).cloned())
        };
        let moved = status_move(&pane, &result, agent);
        if let Some(e) = status_event(&moved) {
            self.ctx.events.emit(e);
        }
        CoreReply::Applied {
            accepted: moved.accepted,
            previous: moved.previous,
            state: moved.state,
            raised_attention: moved.raised_attention,
            finished: moved.finished,
            agent: moved.agent,
        }
    }

    fn observe(&self, readings: Vec<Reading>, at: f64) -> CoreReply {
        let table = readings
            .iter()
            .any(|r| r.session_pid.is_some())
            .then(|| table(self.host.as_ref()))
            .flatten();
        let mut changes = Vec::new();
        for r in readings {
            let Some(id) = pane_id(&r.pane) else {
                continue;
            };
            // "" is the shell at its prompt, a name presence, None unread.
            let command = match (r.session_pid, &table) {
                (Some(pid), Some(t)) => match t.foreground(pid) {
                    PaneForeground::Shell => Some(String::new()),
                    PaneForeground::Tool { name, .. } => Some(name),
                    PaneForeground::Unknown => None,
                },
                _ => None,
            };
            let read = {
                let mut board = self.board.lock().unwrap();
                board
                    .observe_foreground(id, command.as_deref(), at)
                    .map(|result| (result, board.status(id).cloned()))
            };
            if let Some((result, agent)) = read {
                let moved = status_move(&r.pane, &result, agent);
                if let Some(e) = status_event(&moved) {
                    self.ctx.events.emit(e);
                }
                changes.push(moved);
            }
        }
        CoreReply::Observed { changes }
    }

    fn busy(&self, panes: Vec<BusyAsk>, hibernating: bool) -> CoreReply {
        let table = table(self.host.as_ref());
        let mut busy = Vec::new();
        for ask in panes {
            let front = table
                .as_ref()
                .map_or(PaneForeground::Unknown, |t| t.foreground(ask.session_pid));
            let command = match &front {
                PaneForeground::Shell => continue,
                // Unreadable is busy (B2).
                PaneForeground::Unknown => "unknown".to_owned(),
                PaneForeground::Tool { name, .. } => name.clone(),
            };
            let status = pane_id(&ask.pane)
                .and_then(|id| self.board.lock().unwrap().status(id).map(|a| a.state));
            if hibernating
                && hands_off_quietly(&front, status, false)
                && !table
                    .as_ref()
                    .is_some_and(|t| t.detached_work(ask.session_pid))
            {
                continue;
            }
            busy.push(BusyPane {
                pane: short_id(&ask.pane),
                command,
            });
        }
        CoreReply::BusyPanes { busy }
    }

    fn session_pid(&self, session: &str) -> Option<i32> {
        match self.host.call(&HostRequest::SessionPid {
            session: session.to_owned(),
        })? {
            HostReply::Pid { pid } => pid,
            _ => None,
        }
    }

    fn rest(&self, ask: &RestAsk) -> PaneRest {
        let pane = self.pane(ask.session.clone());
        let front = pane.foreground();
        let background_work = matches!(front, PaneForeground::Tool { .. }) && pane.detached_work();
        let f = &ask.facts;
        let agent = match (&f.harness, &f.session) {
            (Some(harness), Some(s)) => Some(AgentInfo {
                harness: harness.clone(),
                session: s.id.clone(),
                cwd: s.cwd.clone().or_else(|| f.cwd.clone()),
                config: login_config_dir(
                    harness,
                    f.running_account.as_deref(),
                    f.spawned_account.as_deref(),
                    &self.ctx.accounts,
                ),
            }),
            _ => None,
        };
        let mut rest = PaneRest {
            front,
            status: f.status,
            background_work,
            prompt_box_empty: None,
            transcript_at: agent
                .as_ref()
                .and_then(|a| modification_date(&self.ctx.home, a)),
        };
        if needs_prompt_box(&rest)
            && let PaneForeground::Tool { name, .. } = &rest.front
            && let Some(harness) = zetty_model::agents::harness_from_name(name)
        {
            rest.prompt_box_empty = pane
                .screen()
                .ok()
                .map(|vt| zetty_model::prompt_box::box_is_empty(&vt, &harness));
        }
        rest
    }

    fn teardown(&self, asks: &[TeardownAsk], exits: bool, together: bool) -> CoreReply {
        let table = table(self.host.as_ref());
        let pids: Vec<Option<i32>> = asks.iter().map(|a| self.session_pid(&a.session)).collect();
        if let Some(t) = &table {
            let with_pid: Vec<(String, i32)> = asks
                .iter()
                .zip(&pids)
                .filter_map(|(a, p)| p.map(|p| (a.session.clone(), p)))
                .collect();
            let codex = codex_panes(&with_pid, t);
            let clock = self.ctx.clock.as_ref();
            if together {
                std::thread::scope(|scope| {
                    for session in &codex {
                        let pane = self.pane(session.clone());
                        scope.spawn(move || stop_codex_terminals(pane.as_ref(), clock));
                    }
                });
            } else {
                // One at a time: a closed pane is ended by two routes at
                // once, and both typing `/stop` would leave `/stop/stop`.
                let _one = self.codex_stop.lock().unwrap();
                for session in &codex {
                    stop_codex_terminals(self.pane(session.clone()).as_ref(), clock);
                }
            }
        }
        let fronts: Vec<(String, PaneForeground, Option<AgentState>)> = asks
            .iter()
            .zip(&pids)
            .map(|(a, pid)| {
                let front = match (exits, pid, &table) {
                    (true, Some(pid), Some(t)) => t.foreground(*pid),
                    _ => PaneForeground::Unknown,
                };
                (a.session.clone(), front, a.status)
            })
            .collect();
        let plan = teardown_plan(&fronts);
        for session in &plan.exit {
            let _ = self.pane(session.clone()).send(EXIT_INPUT);
        }
        CoreReply::Teardown {
            exit: plan.exit,
            all: plan.all,
        }
    }

    fn hibernate(
        &self,
        project: String,
        kind: HibernateKind,
        asks: Vec<HibernateAsk>,
        asker: Option<String>,
    ) -> CoreReply {
        if self.runs.lock().unwrap().contains_key(&project) {
            return CoreReply::Refused {
                message: "this project is already being hibernated".into(),
            };
        }
        let panes: Vec<HibernatePane> = asks
            .into_iter()
            .map(|a| HibernatePane {
                facts: a.facts,
                pane: self.pane(a.session),
                title: a.title,
                last_activity: a.last_activity,
            })
            .collect();
        let records = capture_records(
            &project,
            &panes,
            kind,
            self.now(),
            &self.ctx.home,
            &self.ctx.accounts,
            &mut BTreeSet::new(),
        );
        let finished = Arc::new(AtomicBool::new(false));
        let done = {
            let (finished, runs, store, events, project) = (
                finished.clone(),
                self.runs.clone(),
                self.records.clone(),
                self.ctx.events.clone(),
                project.clone(),
            );
            Box::new(move |outcome: RunOutcome| {
                finished.store(true, Ordering::SeqCst);
                runs.lock().unwrap().remove(&project);
                let (outcome, pane, reason) = match outcome {
                    RunOutcome::PutAway { compacted } => match save_put_away(&store, &compacted) {
                        Ok(()) => ("put_away", None, None),
                        Err(e) => ("left_awake", None, Some(e)),
                    },
                    RunOutcome::LeftAwake { pane, reason } => {
                        ("left_awake", Some(pane), Some(reason))
                    }
                    RunOutcome::Cancelled => ("cancelled", None, None),
                };
                events.emit(Event::HibernationFinished {
                    project,
                    outcome: outcome.into(),
                    pane,
                    reason,
                });
            })
        };
        let (run, answer) = HibernationRun::start(
            &project,
            records,
            panes,
            asker.as_deref(),
            self.ctx.clone(),
            &self.compactor,
            done,
        );
        // Kept while it runs; one that ended inside `start` is not.
        let mut runs = self.runs.lock().unwrap();
        if !finished.load(Ordering::SeqCst) {
            runs.insert(project, run);
        }
        CoreReply::Hibernating {
            compact_self: answer == SelfAnswer::Compact,
        }
    }

    fn plan_wake(&self, choice: Option<WakeChoice>, panes: Vec<WakeAsk>) -> CoreReply {
        let model_accounts = self.model_accounts();
        let lines = panes
            .into_iter()
            .filter_map(|ask| {
                let r = self.records.load(&ask.pane)?;
                let login = resume_login(
                    &r.agent,
                    r.account_id.as_deref(),
                    ask.spawned_account.as_deref(),
                    &self.ctx.accounts,
                );
                let exists = conversation_exists(&self.ctx.home, &r.agent_info(), &model_accounts);
                let line = plan_pane(Some(&r), choice, &login, exists);
                apply_wake(
                    &self.records,
                    &r,
                    choice.or(r.wake).unwrap_or_default(),
                    &line,
                );
                Some(PlannedLine {
                    pane: ask.pane,
                    harness: r.agent,
                    line,
                })
            })
            .collect();
        CoreReply::WakeLines { lines }
    }

    fn plan_pane_wake(
        &self,
        project: &str,
        panes: &[WakeAsk],
        start: &str,
        keep: &str,
    ) -> CoreReply {
        let ids: Vec<String> = panes.iter().map(|p| p.pane.clone()).collect();
        let set: BTreeSet<String> = ids.iter().cloned().collect();
        let waiting = waiting_handoffs(&self.records.all(), project, &set);
        let start = match start.split_once(':') {
            Some(("handoff", r)) => match picked(&waiting, r) {
                Some(w) => PaneStart::Handoff(w.surface.clone()),
                None => return error(format!("no handoff of pane {r} is waiting")),
            },
            Some(("fresh", h)) => match zetty_model::agents::harness_from_name(h) {
                Some(h @ (Harness::Claude | Harness::Codex)) => PaneStart::Fresh(h),
                _ => {
                    return error(format!(
                        "a pane starts fresh with claude or codex, not {h:?}"
                    ));
                }
            },
            None if start == "shell" => PaneStart::Shell,
            _ => {
                return error(format!(
                    "a pane starts as handoff:<pane>, fresh:<harness> or shell, not {start:?}"
                ));
            }
        };
        let spawned = panes
            .iter()
            .find(|p| p.pane == keep)
            .and_then(|p| p.spawned_account.clone());
        let picked_record = match &start {
            PaneStart::Handoff(s) => waiting.iter().find(|w| &w.surface == s),
            _ => None,
        };
        let (login, exists) = match picked_record {
            Some(r) => (
                resume_login(
                    &r.agent,
                    r.account_id.as_deref(),
                    spawned.as_deref(),
                    &self.ctx.accounts,
                ),
                conversation_exists(&self.ctx.home, &r.agent_info(), &self.model_accounts()),
            ),
            None => Default::default(),
        };
        let wake = plan_one_pane(&ids, &waiting, &start, keep, &login, exists);
        // Filed under a new id, a handoff not picked is not overwritten the
        // next time the kept pane hands off.
        for (old, new) in &wake.rekey {
            if let Some(mut r) = self.records.load(old) {
                r.surface = new.clone();
                if self.records.save(&r).is_ok() {
                    self.records.remove(old);
                }
            }
        }
        if let Some(spent) = &wake.remove_record {
            self.records.remove(spent);
        }
        CoreReply::PaneWake { wake }
    }
}
