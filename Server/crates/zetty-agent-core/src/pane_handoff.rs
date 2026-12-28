//! Handing a pane's work to a fresh session: the agent writes a brief,
//! quits, and a new session (on the same login or another) starts on it in
//! the same pane (the app's `TerminalViewController+AgentHandoff`). The
//! brief-only mode quits and keeps the brief, for `zetty move` to carry.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use zetty_model::agents::{AgentState, Harness, harness_from_name};
use zetty_model::prompt_box::{Readiness, readiness};

use crate::accounts::{Target, resolve_target};
use crate::compact::{Timing, submit};
use crate::foreground::PaneForeground;
use crate::lines::{
    brief_path, launch_line, launch_marker, login_account_id, resume_login, write_prompt,
};
use crate::relaunch::{Finish, RelaunchJob, RelaunchTiming, quit_for, run_relaunch};
use crate::restart::{PaneFacts, Restarts, display_name, short_id};
use crate::seams::{CoreCtx, Event, JobKind, Pane};

/// A brief its session never read is swept after a day.
pub const STALE_AFTER: f64 = 86_400.0;
/// How long the outgoing agent has to write its brief.
pub const WRITE_TIMEOUT: f64 = 600.0;
/// Ticks of an unchanged brief before a Claude whose hooks said nothing is
/// taken to have finished it: without hooks its box looks the same while
/// it works.
const STEADY_TICKS_WITHOUT_HOOKS: u32 = 5;
const TICK: Duration = Duration::from_secs(1);

/// What happens once the brief is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffMode {
    /// Quit the agent and start the new session on the brief.
    Relaunch,
    /// Quit the agent and keep the brief: another machine picks it up.
    BriefOnly,
}

pub struct HandoffRequest {
    /// The account or harness to hand to; `None` is a fresh session on the
    /// same login.
    pub to: Option<String>,
    /// The agent asked itself (`/z-handoff`): it submits the write prompt,
    /// so nothing is typed and its own turn is not refused.
    pub asking: bool,
    pub force: bool,
    pub mode: HandoffMode,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HandoffStart {
    /// The prompt the asking agent submits itself.
    Asked(String),
    Started,
    Refused(String),
    /// Mid-turn, and the caller did not force it.
    Declined,
}

pub const ALREADY: &str = "This pane is already being handed off; its agent is writing the brief.";
pub const RESTARTING: &str = "This pane's agent is restarting.";
pub const NO_AGENT: &str = "No Claude or Codex is running in this pane.";

/// The CLI's answer to a declined handoff.
pub fn mid_turn_message(pane: &str) -> String {
    format!(
        "the agent in pane {} is running a turn — pass --force to interrupt it and hand off",
        short_id(pane)
    )
}

/// A brief the new session has been told to read, deleted once it has:
/// at the end of its first turn. Claude reports `idle` as it starts, so
/// only an `idle` after a `running` counts there; Codex's one hook is turn
/// ended. A question is not the turn's end (often the permission to read
/// the brief itself); the session ending counts, as nobody is left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingBrief {
    pub path: PathBuf,
    pub harness: Harness,
    pub saw_turn: bool,
}

impl PendingBrief {
    pub fn new(path: PathBuf, harness: Harness) -> PendingBrief {
        PendingBrief {
            path,
            harness,
            saw_turn: false,
        }
    }

    /// True when the brief has served its purpose.
    pub fn observe(&mut self, state: AgentState) -> bool {
        match state {
            AgentState::Running => {
                self.saw_turn = true;
                false
            }
            AgentState::Idle => self.harness == Harness::Codex || self.saw_turn,
            AgentState::NeedsAttention => false,
            AgentState::Ended => true,
        }
    }
}

/// A handoff waiting on its brief.
struct Waiting {
    cancelled: Arc<AtomicBool>,
    /// The old agent's latest hook status: Claude's word on its turn.
    status: Option<AgentState>,
    harness: Harness,
}

struct Pending {
    brief: PendingBrief,
    /// The old conversation, whose own events are not the new one's.
    old_session: Option<String>,
}

#[derive(Default)]
struct Inner {
    waiting: Mutex<HashMap<String, Waiting>>,
    pending: Mutex<HashMap<String, Pending>>,
    /// Panes whose agent is being quit and relaunched for a handoff.
    relaunching: Mutex<HashSet<String>>,
}

#[derive(Clone, Default)]
pub struct Handoffs {
    inner: Arc<Inner>,
}

impl Handoffs {
    pub fn is_waiting(&self, pane: &str) -> bool {
        self.inner.waiting.lock().unwrap().contains_key(pane)
    }

    /// Calls off a handoff still waiting on its brief; the agent keeps
    /// running. False when none was waiting.
    pub fn cancel(&self, pane: &str) -> bool {
        match self.inner.waiting.lock().unwrap().remove(pane) {
            Some(w) => {
                w.cancelled.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }

    /// Calls off every handoff still waiting on its brief (a host closing).
    pub fn cancel_all(&self) {
        for (_, w) in self.inner.waiting.lock().unwrap().drain() {
            w.cancelled.store(true, Ordering::SeqCst);
        }
    }

    pub fn start(
        &self,
        facts: PaneFacts,
        req: HandoffRequest,
        pane: Arc<dyn Pane>,
        ctx: Arc<CoreCtx>,
        restarts: &Restarts,
    ) -> HandoffStart {
        if self.is_waiting(&facts.pane) {
            return HandoffStart::Refused(ALREADY.into());
        }
        if restarts.is_restarting(&facts.pane) {
            return HandoffStart::Refused(RESTARTING.into());
        }
        let Some(harness) = facts.harness.clone().filter(|h| quit_for(h).is_some()) else {
            return HandoffStart::Refused(NO_AGENT.into());
        };
        let running = facts.running_account.as_deref();
        let spawned = facts.spawned_account.as_deref();
        let current = login_account_id(&harness, running, spawned, &ctx.accounts);
        let target = match resolve_target(req.to.as_deref(), &harness, &current, &ctx.accounts) {
            Ok(t) => t,
            Err(e) => return HandoffStart::Refused(e.to_string()),
        };
        // The asking agent is running the command that asked: that is its
        // turn, and nothing is typed into it.
        let mid_turn = !req.asking && facts.status == Some(AgentState::Running);
        if mid_turn && !req.force {
            return HandoffStart::Declined;
        }

        let brief = brief_path(&facts.pane, &ctx.home);
        let transfers = brief.parent().map(Path::to_path_buf).unwrap_or_default();
        // Private: a brief holds whatever the conversation did.
        let _ = std::fs::create_dir_all(&transfers);
        let _ = std::fs::set_permissions(&transfers, std::fs::Permissions::from_mode(0o700));
        // A brief left from an earlier handoff of this pane is not this one's.
        let _ = std::fs::remove_file(&brief);
        self.inner.pending.lock().unwrap().remove(&facts.pane);
        sweep_stale_briefs(&transfers, ctx.clock.now());

        let cancelled = Arc::new(AtomicBool::new(false));
        {
            let mut waiting = self.inner.waiting.lock().unwrap();
            if waiting.contains_key(&facts.pane) {
                return HandoffStart::Refused(ALREADY.into());
            }
            waiting.insert(
                facts.pane.clone(),
                Waiting {
                    cancelled: cancelled.clone(),
                    status: facts.status,
                    harness: harness.clone(),
                },
            );
        }
        let prompt = write_prompt(&brief);
        if !req.asking {
            // Typed here, so a draft in the box is the caller's answer.
            if let Err(reason) = submit(
                pane.as_ref(),
                &prompt,
                &harness,
                mid_turn,
                &Timing::APP,
                &cancelled,
            ) {
                self.cancel(&facts.pane);
                return HandoffStart::Refused(format!("nothing was handed off: {reason}"));
            }
        }
        let job = Job {
            handoffs: self.clone(),
            facts,
            harness,
            target,
            brief,
            mode: req.mode,
            cancelled,
            pane,
            ctx,
            restarts: restarts.clone(),
        };
        std::thread::spawn(move || job.run());
        if req.asking {
            HandoffStart::Asked(prompt)
        } else {
            HandoffStart::Started
        }
    }

    /// A hook report from the pane: the old agent's status while its brief
    /// is written, and the new session's turns, which delete the brief once
    /// it has read it.
    pub fn observe(&self, pane: &str, harness: &Harness, state: AgentState, session: Option<&str>) {
        if let Some(w) = self.inner.waiting.lock().unwrap().get_mut(pane)
            && &w.harness == harness
        {
            w.status = Some(state);
        }
        let mut pending = self.inner.pending.lock().unwrap();
        let Some(p) = pending.get_mut(pane) else {
            return;
        };
        if &p.brief.harness != harness {
            return;
        }
        // The old session quitting, mid-relaunch, is not the new one ending.
        if state == AgentState::Ended && self.inner.relaunching.lock().unwrap().contains(pane) {
            return;
        }
        if session.is_some() && session == p.old_session.as_deref() {
            return;
        }
        if p.brief.observe(state) {
            let _ = std::fs::remove_file(&p.brief.path);
            pending.remove(pane);
        }
    }
}

/// Removes briefs older than `STALE_AFTER`: their session never took a
/// turn, hooks are off, or the handoff failed after writing.
pub fn sweep_stale_briefs(transfers: &Path, now: f64) {
    let Ok(dir) = std::fs::read_dir(transfers) else {
        return;
    };
    for entry in dir.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        if modified.is_some_and(|m| m.as_secs_f64() < now - STALE_AFTER) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// One handoff from the write prompt to its end, on a thread of its own.
struct Job {
    handoffs: Handoffs,
    facts: PaneFacts,
    harness: Harness,
    target: Target,
    brief: PathBuf,
    mode: HandoffMode,
    cancelled: Arc<AtomicBool>,
    pane: Arc<dyn Pane>,
    ctx: Arc<CoreCtx>,
    restarts: Restarts,
}

impl Job {
    fn finish(&self, finish: Finish, message: Option<String>) {
        self.ctx.events.emit(Event::JobFinished {
            pane: self.facts.pane.clone(),
            job: JobKind::Handoff,
            finish,
            message,
        });
    }

    fn run(self) {
        let deadline = self.ctx.clock.now() + WRITE_TIMEOUT;
        let mut last_size: Option<u64> = None;
        let mut steady = 0;
        let mut at_rest = false;
        loop {
            if self.cancelled.load(Ordering::SeqCst) {
                return self.finish(Finish::Cancelled, None);
            }
            if self.ctx.clock.now() >= deadline {
                self.handoffs.cancel(&self.facts.pane);
                return self.finish(
                    Finish::DidNotQuit,
                    Some(format!(
                        "{} did not write its brief within {} minutes, so it was left running.",
                        display_name(&self.harness),
                        (WRITE_TIMEOUT / 60.0) as u32
                    )),
                );
            }
            if self.ready(&mut last_size, &mut steady, &mut at_rest) {
                break;
            }
            self.ctx.clock.sleep(TICK);
        }
        // A cancel that lands now still wins.
        if self
            .handoffs
            .inner
            .waiting
            .lock()
            .unwrap()
            .remove(&self.facts.pane)
            .is_none()
        {
            return self.finish(Finish::Cancelled, None);
        }
        self.proceed();
    }

    /// One tick of the wait: the brief exists, has held its size, and the
    /// agent is at rest.
    fn ready(&self, last_size: &mut Option<u64>, steady: &mut u32, at_rest: &mut bool) -> bool {
        let size = std::fs::metadata(&self.brief).map(|m| m.len()).unwrap_or(0);
        if size == 0 {
            *last_size = None;
            *steady = 0;
            return false;
        }
        if Some(size) != *last_size {
            *at_rest = false;
            *steady = 0;
        } else {
            *steady += 1;
        }
        *last_size = Some(size);
        if *steady < 1 {
            return false;
        }
        // Claude's hooks say whether its turn is over; its box looks the
        // same either way. Codex's hook cannot say, and its screen can.
        let status = self
            .handoffs
            .inner
            .waiting
            .lock()
            .unwrap()
            .get(&self.facts.pane)
            .and_then(|w| w.status);
        if self.harness == Harness::Claude {
            if let Some(status) = status {
                return status != AgentState::Running;
            }
            if *steady < STEADY_TICKS_WITHOUT_HOOKS {
                return false;
            }
        }
        if *at_rest {
            return true;
        }
        *at_rest = self
            .pane
            .screen()
            .is_ok_and(|s| readiness(&s, &self.harness) == Readiness::Ready);
        false
    }

    /// The brief is written: quit the agent, and start the new session on it.
    fn proceed(self) {
        let pane_id = self.facts.pane.clone();
        let Some((claim, cancelled)) = self.restarts.claim(&pane_id) else {
            return self.finish(Finish::CouldNotQuit, Some(RESTARTING.into()));
        };
        let new = self.target.harness.clone();
        let line = match self.mode {
            HandoffMode::BriefOnly => None,
            HandoffMode::Relaunch => {
                let login = resume_login(
                    &new,
                    Some(&self.target.account_id),
                    self.facts.spawned_account.as_deref(),
                    &self.ctx.accounts,
                );
                let Some(line) = launch_line(&new, &login, self.facts.cwd.as_deref(), &self.brief)
                else {
                    return self.finish(
                        Finish::NoLine,
                        Some("That harness cannot be started on a brief.".into()),
                    );
                };
                self.handoffs.inner.pending.lock().unwrap().insert(
                    pane_id.clone(),
                    Pending {
                        brief: PendingBrief::new(self.brief.clone(), new.clone()),
                        old_session: self.facts.session.as_ref().map(|s| s.id.clone()),
                    },
                );
                Some(line)
            }
        };
        self.ctx.events.emit(Event::JobStarted {
            pane: pane_id.clone(),
            job: JobKind::Handoff,
        });
        self.handoffs
            .inner
            .relaunching
            .lock()
            .unwrap()
            .insert(pane_id.clone());
        let finish = run_relaunch(
            RelaunchJob {
                pane: self.pane.as_ref(),
                clock: self.ctx.clock.as_ref(),
                old: self.harness.clone(),
                returning: new.clone(),
                line,
                find_line: None,
                marker: launch_marker(&self.brief),
                keeping_input: false,
                cancelled: &cancelled,
                kill: self.ctx.kill.as_ref(),
            },
            &RelaunchTiming::default(),
        );
        self.handoffs
            .inner
            .relaunching
            .lock()
            .unwrap()
            .remove(&pane_id);
        drop(claim);
        if finish != Finish::Back && self.still_the_old_agent() {
            // There is no new session to read it.
            self.handoffs.inner.pending.lock().unwrap().remove(&pane_id);
        }
        let message = match finish {
            Finish::Back | Finish::Cancelled => None,
            Finish::DidNotComeBack => Some(format!(
                "The new {} session was started but has not come up yet.",
                display_name(&new)
            )),
            _ => Some(format!(
                "{} did not quit, so no new session was started. Its brief is at {}.",
                display_name(&self.harness),
                self.brief.display()
            )),
        };
        self.finish(finish, message);
    }

    fn still_the_old_agent(&self) -> bool {
        matches!(self.pane.foreground(), PaneForeground::Tool { name, .. }
            if harness_from_name(&name).as_ref() == Some(&self.harness))
    }
}
