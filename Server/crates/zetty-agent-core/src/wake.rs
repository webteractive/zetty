//! How a hibernated project comes back: the whole layout, each pane from
//! its own handoff (`zetty wake`), or one pane started as picked on the
//! hibernated screen, the other handoffs left waiting (the app's
//! `HandoffWake`, `queueHandoffWake`, `wakeProject(_:startingWith:)`,
//! `consumeHandoff` and `deliverAfterSpawn`'s guard).

use std::collections::BTreeSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zetty_model::Id;
use zetty_model::agents::{Harness, harness_from_name};
use zetty_model::handoff::compaction_line;

use crate::foreground::PaneForeground;
use crate::lines::{ResumeLogin, WakeChoice, WakePlan, fresh_command, typed, wake_plan};
use crate::records::{HandoffRecord, RecordStore};
use crate::seams::{Clock, Pane};

/// How long after its wake line a record is consumed on a probe's word
/// alone: hooks are optional, and by then the harness has long started.
pub const CONSUME_BACKSTOP: f64 = 60.0;
/// The most a resume line waits for its new shell to settle.
pub const RESUME_GRACE: f64 = 4.0;
/// How long a wake line waits for the pane's shell to be in front (zettyd's
/// old `RESUME_WITHIN`).
pub const SHELL_WITHIN: f64 = 10.0;
const SETTLE_POLL: Duration = Duration::from_millis(500);

/// What a woken pane's shell is given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WakeLine {
    /// Typed once the shell is up. `resuming` is the agent's own
    /// conversation coming back ("Resuming handoff…"), else a new one.
    Agent { line: String, resuming: bool },
    /// Nothing: a shell at the pane's folder.
    Shell,
}

fn from_plan(plan: WakePlan) -> WakeLine {
    match plan {
        WakePlan::Resume(line) => WakeLine::Agent {
            line,
            resuming: true,
        },
        WakePlan::Fresh(line) => WakeLine::Agent {
            line,
            resuming: false,
        },
        WakePlan::PlainShell => WakeLine::Shell,
    }
}

/// One pane of a whole-layout wake. A project is only put away once its
/// agents compacted, so a pane without a record never had one (W1). The
/// choice picked for this wake wins, then the one a quit interrupted, then
/// resume. `conversation_exists` matters only to a resume.
pub fn plan_pane(
    record: Option<&HandoffRecord>,
    choice: Option<WakeChoice>,
    login: &ResumeLogin,
    conversation_exists: bool,
) -> WakeLine {
    let Some(r) = record else {
        return WakeLine::Shell;
    };
    let choice = choice.or(r.wake).unwrap_or_default();
    from_plan(wake_plan(
        &r.agent,
        &r.session_id,
        r.cwd.as_deref(),
        choice,
        login,
        conversation_exists,
    ))
}

/// What a planned pane does to its record: a line still to be typed marks
/// it on its way back, so a quit before the line goes types it again, the
/// way it was picked; a shell wake spends it.
pub fn apply_wake(
    store: &RecordStore,
    record: &HandoffRecord,
    choice: WakeChoice,
    line: &WakeLine,
) {
    match line {
        WakeLine::Shell => store.remove(&record.surface),
        WakeLine::Agent { .. } if record.wake != Some(choice) => {
            let mut chosen = record.clone();
            chosen.wake = Some(choice);
            let _ = store.save(&chosen);
        }
        WakeLine::Agent { .. } => {}
    }
}

/// The handoffs waiting to be picked in a project, newest first.
pub fn waiting_handoffs(
    records: &[HandoffRecord],
    project: &str,
    panes: &BTreeSet<String>,
) -> Vec<HandoffRecord> {
    let mut waiting: Vec<HandoffRecord> = records
        .iter()
        .filter(|r| r.is_waiting(project, panes))
        .cloned()
        .collect();
    waiting.sort_by(|a, b| {
        b.requested_at
            .total_cmp(&a.requested_at)
            .then_with(|| b.surface.cmp(&a.surface))
    });
    waiting
}

/// What the one pane of a waking project starts with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum PaneStart {
    /// The waiting handoff filed under this pane id.
    Handoff(String),
    /// A new conversation in this harness.
    Fresh(Harness),
    Shell,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnePaneWake {
    /// The pane the layout collapses to.
    pub keep_pane: String,
    /// Waiting records to file under a new id (old → new): one filed under
    /// the kept pane that was not picked would be overwritten the next
    /// time that pane hands off.
    pub rekey: Vec<(String, String)>,
    pub line: WakeLine,
    /// The picked record, spent by this wake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_record: Option<String>,
}

/// A fresh pane id in the form of `like`: the app's upper-case UUID, or
/// zettyd's 32 hex digits.
fn new_id_like(like: &str) -> String {
    let hex = Id::random().to_string();
    if !like.contains('-') {
        return hex;
    }
    let u = hex.to_uppercase();
    format!(
        "{}-{}-{}-{}-{}",
        &u[..8],
        &u[8..12],
        &u[12..16],
        &u[16..20],
        &u[20..]
    )
}

/// Wakes a hibernated project as one pane, `keep_pane` (the picked
/// handoff's own pane when the layout still has it), started as picked.
/// Its other handoffs are not put back as a layout: they wait, offered
/// again whenever a tab or split is added.
pub fn plan_one_pane(
    _project_panes: &[String],
    waiting: &[HandoffRecord],
    start: &PaneStart,
    keep_pane: &str,
    login: &ResumeLogin,
    exists: bool,
) -> OnePaneWake {
    let picked = match start {
        PaneStart::Handoff(id) => waiting.iter().find(|r| &r.surface == id),
        _ => None,
    };
    let rekey = waiting
        .iter()
        .filter(|r| r.surface == keep_pane && Some(&r.surface) != picked.map(|p| &p.surface))
        .map(|r| (r.surface.clone(), new_id_like(&r.surface)))
        .collect();
    let line = match (start, picked) {
        (PaneStart::Handoff(_), Some(r)) => {
            plan_pane(Some(r), Some(WakeChoice::Resume), login, exists)
        }
        (PaneStart::Fresh(h), _) => fresh_command(h, None, &ResumeLogin::default())
            .map(|line| WakeLine::Agent {
                line,
                resuming: false,
            })
            .unwrap_or(WakeLine::Shell),
        _ => WakeLine::Shell,
    };
    OnePaneWake {
        keep_pane: keep_pane.to_owned(),
        rekey,
        line,
        remove_record: picked.map(|r| r.surface.clone()),
    }
}

/// The woken pane's agent is back once a live hook event names its pane;
/// the startup replay describes sessions that may be long gone.
pub fn consumes_on_event(waking: bool, replay: bool) -> bool {
    waking && !replay
}

/// The backstop for a harness that never reports through a hook: the
/// record's agent is seen in front.
pub fn consumes_at_backstop(front: &PaneForeground, harness: &Harness) -> bool {
    matches!(front, PaneForeground::Tool { name, .. }
        if harness_from_name(name).as_ref() == Some(harness) && compaction_line(harness).is_some())
}

/// How typing a wake line went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeTyping {
    /// Typed into the pane's shell.
    Typed,
    /// An agent was already in front: it is back without the line.
    AgentBack,
    /// No shell came to the front in time (or the line could not be sent).
    NoShell,
}

/// What becomes of a record on its way back once its line was tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordAfter {
    /// Kept until the agent is seen back (its first report, or the backstop).
    Watch,
    /// The agent is back: the record is spent.
    Spend,
    /// Back to waiting to be picked, never typed by a later start into a
    /// shell somebody is using.
    Unmark,
}

pub fn record_after(typing: WakeTyping) -> RecordAfter {
    match typing {
        WakeTyping::Typed => RecordAfter::Watch,
        WakeTyping::AgentBack => RecordAfter::Spend,
        WakeTyping::NoShell => RecordAfter::Unmark,
    }
}

/// A record on its way back, waiting to be picked again.
pub fn unmark(store: &RecordStore, surface: &str) {
    if let Some(mut r) = store.load(surface).filter(|r| r.wake.is_some()) {
        r.wake = None;
        let _ = store.save(&r);
    }
}

/// Types a wake line into a new shell once its screen holds still (at most
/// `RESUME_GRACE`), the line cleared first. Only a shell takes it: a live
/// agent (W4) is left alone; any other program or a front that cannot be
/// read is waited on for `SHELL_WITHIN`, then left alone.
pub fn type_wake_line(pane: &dyn Pane, clock: &dyn Clock, line: &str) -> WakeTyping {
    let start = clock.now();
    let mut last: Option<String> = None;
    while clock.now() - start < RESUME_GRACE {
        let screen = pane.screen().ok().filter(|s| !s.trim().is_empty());
        if screen.is_some() && screen == last {
            break;
        }
        last = screen;
        clock.sleep(SETTLE_POLL);
    }
    loop {
        match pane.foreground() {
            PaneForeground::Shell => {
                return match pane.send(&typed(line)) {
                    Ok(()) => WakeTyping::Typed,
                    Err(_) => WakeTyping::NoShell,
                };
            }
            // Already back: typing would land in it.
            PaneForeground::Tool { name, .. } if harness_from_name(&name).is_some() => {
                return WakeTyping::AgentBack;
            }
            _ if clock.now() - start >= SHELL_WITHIN => return WakeTyping::NoShell,
            _ => clock.sleep(SETTLE_POLL),
        }
    }
}
