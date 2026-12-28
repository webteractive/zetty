//! `hibernate-after`: a project nobody has used for the set time is put
//! away, its agents handing off first, unless a pane holds work that a
//! handoff would lose (the app's `HibernationEligibility`,
//! `HibernationPolicy`, `evaluateAutoHibernation` and `noteUserInput`).
//!
//! An idle agent at its prompt does not keep its project awake: those are
//! the projects holding the most memory.

use serde::{Deserialize, Serialize};
use zetty_model::agents::{AgentState, harness_from_name};
use zetty_model::handoff::compaction_line;

use crate::foreground::PaneForeground;

/// How often a pass runs.
pub const PASS_EVERY: f64 = 60.0;
/// How long a pass may stay out before it is given up on: its reads are
/// bounded one by one, this covers a listing that hangs.
pub const PASS_STALE: f64 = 300.0;

/// One pane, as a pass read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaneRest {
    pub front: PaneForeground,
    /// The hook state, never the displayed one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AgentState>,
    /// The program in front has a command of its own still running.
    pub background_work: bool,
    /// `None` when the box was not read, or could not be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_box_empty: Option<bool>,
    /// When its conversation was last written, subagents included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_at: Option<f64>,
}

fn handoff_agent(name: &str) -> bool {
    harness_from_name(name).is_some_and(|h| compaction_line(&h).is_some())
}

fn at_rest(status: Option<AgentState>) -> bool {
    // `NeedsAttention` counts and the screen decides: Claude reports a
    // minute at its prompt the way it reports a question, and a real
    // question replaces the box with a menu.
    matches!(status, Some(AgentState::Idle | AgentState::NeedsAttention))
}

/// Whether this pane keeps its project awake.
pub fn keeps_awake(p: &PaneRest) -> bool {
    if p.status == Some(AgentState::Running) {
        return true;
    }
    match &p.front {
        // What could not be read is not idle (B2).
        PaneForeground::Unknown => true,
        // A shell in front: the hook's word is all there is.
        PaneForeground::Shell => p.status == Some(AgentState::NeedsAttention),
        // Only an agent that can leave a handoff, proven at rest, with
        // nothing of its own still running, at an empty box, may go.
        PaneForeground::Tool { name, .. } => {
            !(handoff_agent(name) && at_rest(p.status))
                || p.background_work
                || p.prompt_box_empty != Some(true)
        }
    }
}

/// Whether reading this pane's screen could change the answer, so a pass
/// only reads the screens that matter.
pub fn needs_prompt_box(p: &PaneRest) -> bool {
    matches!(&p.front, PaneForeground::Tool { name, .. } if handoff_agent(name))
        && !p.background_work
        && at_rest(p.status)
}

/// A project, as a pass sees it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectUse {
    pub id: String,
    pub is_home: bool,
    /// The one in front.
    pub active: bool,
    pub hibernated: bool,
    /// Its own settings turn `hibernate-after` off.
    pub auto_disabled: bool,
    /// Woken by hand and not typed into since.
    pub kept_awake: bool,
    /// Shown in a window or tile now.
    pub on_screen: bool,
    /// When it was last on screen or typed into (seconds since 1970).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<f64>,
    /// A hibernate of it is under way.
    pub preparing: bool,
}

/// Seconds since the project was last active: the latest of its use and
/// its agents' transcript writes; 0 when nothing is known, so a project
/// seen for the first time gets a full window.
pub fn idle_for(last_used_at: Option<f64>, transcripts: &[f64], now: f64) -> f64 {
    last_used_at
        .into_iter()
        .chain(transcripts.iter().copied())
        .reduce(f64::max)
        .map_or(0.0, |latest| (now - latest).max(0.0))
}

/// Whether to put the project away now. Home never is: nothing offers a
/// way to hibernate it, so a timer must not create a state nobody can
/// undo. Nor one kept awake, in front, on screen or on its way already.
pub fn should_hibernate(p: &ProjectUse, panes: &[PaneRest], after: f64, now: f64) -> bool {
    if after <= 0.0
        || p.is_home
        || p.active
        || p.on_screen
        || p.hibernated
        || p.auto_disabled
        || p.kept_awake
        || p.preparing
    {
        return false;
    }
    if panes.iter().any(keeps_awake) {
        return false;
    }
    let transcripts: Vec<f64> = panes.iter().filter_map(|p| p.transcript_at).collect();
    idle_for(p.last_used_at, &transcripts, now) >= after
}

/// One pass's settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoPass {
    /// `hibernate-after`, in seconds; 0 is off.
    pub after: f64,
    /// Every project the host has: one alone is never put away.
    pub project_count: usize,
}

impl AutoPass {
    /// The projects worth reading panes for: idle on the use clock alone
    /// (transcripts only make a project less idle). One on screen, or never
    /// seen used, is not: the host stamps both with `now`.
    pub fn candidates(&self, projects: &[ProjectUse], now: f64) -> Vec<String> {
        if self.after <= 0.0 || self.project_count <= 1 {
            return Vec::new();
        }
        projects
            .iter()
            .filter(|p| p.last_used_at.is_some())
            .filter(|p| should_hibernate(p, &[], self.after, now))
            .map(|p| p.id.clone())
            .collect()
    }
}

/// Typing into a project: it is in use again, and no longer kept awake
/// (the timer now runs). True when a hibernate of it is under way, which
/// the host then cancels: typing into a project on its way out is a change
/// of mind.
pub fn note_input(p: &mut ProjectUse, now: f64) -> bool {
    p.last_used_at = Some(now);
    p.kept_awake = false;
    p.preparing
}
