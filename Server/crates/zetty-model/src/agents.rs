//! The agent in each pane: reports from its hooks and probes of the pane's
//! foreground program, folded into one status per pane. Ported from the
//! app's `AgentStatusBoard` (`.hydra/rules/agent-detection.md`); the resume
//! line is the app's `RestartRecovery.resumeCommand`.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::Id;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Harness {
    Claude,
    Codex,
    /// opencode, aider, gemini, hermes, or a harness this build does not know.
    Other(String),
}

/// The harnesses the app knows besides Claude and Codex.
const OTHER_KINDS: &[&str] = &["opencode", "aider", "gemini", "hermes"];

impl From<String> for Harness {
    fn from(s: String) -> Harness {
        let lower = s.to_ascii_lowercase();
        match lower.as_str() {
            "claude" => Harness::Claude,
            "codex" => Harness::Codex,
            known if OTHER_KINDS.contains(&known) => Harness::Other(lower),
            _ => Harness::Other(s),
        }
    }
}

impl From<Harness> for String {
    fn from(h: Harness) -> String {
        match h {
            Harness::Claude => "claude".into(),
            Harness::Codex => "codex".into(),
            Harness::Other(s) => s,
        }
    }
}

impl Harness {
    /// The variable that picks the harness's login (an account), if it has one.
    pub fn config_var(&self) -> Option<&'static str> {
        match self {
            Harness::Claude => Some("CLAUDE_CONFIG_DIR"),
            Harness::Codex => Some("CODEX_HOME"),
            Harness::Other(_) => None,
        }
    }
}

/// The harness a program in front is, by its name or its script's
/// (`codex.js`), any case; `None` for anything else.
pub fn harness_from_name(name: &str) -> Option<Harness> {
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or("");
    match stem {
        "claude" => Some(Harness::Claude),
        "codex" => Some(Harness::Codex),
        known if OTHER_KINDS.contains(&known) => Some(Harness::Other(known.to_owned())),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Running,
    Idle,
    NeedsAttention,
    Ended,
}

impl AgentState {
    /// A hook's event name, in any of the spellings the app accepts.
    pub fn parse(event: &str) -> Option<AgentState> {
        match event.to_ascii_lowercase().as_str() {
            "running" | "active" | "busy" | "start" | "pretooluse" | "posttooluse"
            | "userpromptsubmit" => Some(AgentState::Running),
            "idle" | "stop" | "done" | "finished" => Some(AgentState::Idle),
            "needsattention" | "needs_attention" | "attention" | "notification" | "waiting"
            | "approval" => Some(AgentState::NeedsAttention),
            "ended" | "end" | "exit" | "sessionend" => Some(AgentState::Ended),
            _ => None,
        }
    }
}

/// Where a report came from. The order breaks a tie: two reports with the
/// same time go to the later source (the mod, Glen 2026-11-14).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ReportSource {
    #[default]
    Hook,
    Terminal,
    Mod,
}

/// One timestamped claim about what a pane's agent is doing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentReport {
    pub pane: Id,
    pub harness: Harness,
    pub state: AgentState,
    /// When it happened, in Unix seconds with a fraction. 0 is unknown (an
    /// older helper's line) and sorts as the oldest.
    pub at: f64,
    #[serde(default)]
    pub source: ReportSource,
    /// When the source last confirmed this state, if later than `at` (the
    /// mod rewrites its snapshot while a turn runs). Replay ages from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Which loop asked (`main` or a subagent's id), for tool and permission
    /// events; none speaks for the whole pane.
    #[serde(default, rename = "loop", skip_serializing_if = "Option::is_none")]
    pub loop_id: Option<String>,
    /// The harness's config-dir variable as the hook saw it: "" for the
    /// default login, a path for an account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    /// What the agent asked or said, when the source carried it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl AgentReport {
    /// How far a terminal signal's time can run ahead of the moment it
    /// reports: it is stamped on arrival, a hook or the mod with the time
    /// it happened.
    pub const TERMINAL_STAMP_SLACK: f64 = 1.0;

    /// Whether this replaces `other` as a pane's latest. A needs-you from a
    /// hook or the mod also replaces a terminal signal stamped up to the
    /// slack after it: Claude clears its progress as it stops to ask, and
    /// that clear outranked the prompt (release review, 2026-11-20).
    fn supersedes(&self, other: Option<&AgentReport>) -> bool {
        let Some(other) = other else { return true };
        if self.state == AgentState::NeedsAttention
            && self.source != ReportSource::Terminal
            && other.source == ReportSource::Terminal
            && other.at >= self.at
            && other.at - self.at <= Self::TERMINAL_STAMP_SLACK
        {
            return true;
        }
        self.at > other.at || (self.at == other.at && self.source > other.source)
    }
}

/// What the workspace keeps of a pane's agent: what resuming it needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub harness: Harness,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// "" for the default login, a config dir for an account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
}

impl PaneAgent {
    /// What to keep of it, once the harness has said which conversation it is.
    pub fn info(&self) -> Option<AgentInfo> {
        Some(AgentInfo {
            harness: self.harness.clone(),
            session: self.session.clone()?,
            cwd: self.cwd.clone(),
            config: self.config.clone(),
        })
    }
}

/// What clients are shown for a pane's agent. `state` is never `Ended` on
/// the board (an end clears the pane); a pushed status may say so.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaneAgent {
    pub harness: Harness,
    pub state: AgentState,
    /// The harness's own conversation id, safe to type into a shell.
    pub session: Option<String>,
    pub cwd: Option<String>,
    pub config: Option<String>,
    /// When the status was last reported or confirmed.
    pub updated: f64,
}

/// A status pushed to subscribers.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusChange {
    pub pane: Id,
    pub agent: PaneAgent,
}

/// What applying one report, or a probe reading, did to a pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyResult {
    pub accepted: bool,
    /// The status before (`None`: no agent).
    pub previous: Option<AgentState>,
    /// The status after, unchanged when not accepted.
    pub state: Option<AgentState>,
    /// Post "needs you" now.
    pub raised_attention: bool,
    /// Post the finished-turn banner now.
    pub finished: bool,
}

impl ApplyResult {
    /// The shown status moved, or presence came or went.
    pub fn changed_status(&self) -> bool {
        self.previous != self.state
    }

    fn unchanged(state: Option<AgentState>) -> ApplyResult {
        ApplyResult {
            accepted: false,
            previous: state,
            state,
            raised_attention: false,
            finished: false,
        }
    }
}

#[derive(Default)]
struct Entry {
    latest: Option<AgentReport>,
    agent: Option<PaneAgent>,
    last_attention_at: Option<f64>,
    last_finished_at: Option<f64>,
    misses: u32,
    /// The loops with a prompt still pending ("main" or a subagent id).
    waiting_loops: BTreeSet<String>,
    /// Restored from replay older than `REPLAY_MAX_AGE`: kept until the
    /// probe says whether the agent is still there.
    age_on_probe: bool,
}

impl Entry {
    fn status(&self) -> Option<AgentState> {
        self.agent.as_ref().map(|a| a.state)
    }
}

/// The one reducer for agent status, per pane: the app's
/// `AgentStatusBoard`, rule for rule (`.hydra/rules/agent-detection.md`).
///
/// - The newest report wins, whatever its source; a tie goes to the mod.
/// - Two probes in a row that see the shell at its prompt end the agent.
///   A pane the probe does not cover is decided by reports alone.
/// - Replay restores quietly; a running or waiting report older than
///   `REPLAY_MAX_AGE` waits for the first probe to confirm or age it.
/// - A waiting pane stays waiting until the loop that asked moves on.
/// - "Needs you" and "finished" each post once per `COLLAPSE_WINDOW`.
#[derive(Default)]
pub struct AgentBoard {
    panes: HashMap<Id, Entry>,
}

impl AgentBoard {
    pub const COLLAPSE_WINDOW: f64 = 2.0;
    pub const REPLAY_MAX_AGE: f64 = 900.0;
    pub const PROBE_MISSES_TO_END: u32 = 2;

    pub fn apply(&mut self, mut r: AgentReport, replay: bool, now: f64) -> ApplyResult {
        // No report is newer than the moment it arrives: one stamped in the
        // future pinned the pane until its agent exited.
        r.at = r.at.min(now);
        r.confirmed_at = r.confirmed_at.map(|c| c.min(now));
        let entry = self.panes.entry(r.pane).or_default();
        let previous = entry.status();
        if !r.supersedes(entry.latest.as_ref()) {
            // The other source's report of the same prompt: older, so it
            // loses, but the loop it names is still waiting.
            if r.state == AgentState::NeedsAttention && previous == Some(AgentState::NeedsAttention)
            {
                entry
                    .waiting_loops
                    .insert(r.loop_id.clone().unwrap_or_else(|| "main".into()));
            }
            return ApplyResult::unchanged(previous);
        }
        entry.latest = Some(r.clone());
        entry.age_on_probe = false;

        let (mut raised, mut finished) = (false, false);
        if r.state == AgentState::Ended {
            entry.agent = None;
            entry.waiting_loops.clear();
        } else {
            let mut status = r.state;
            let seen = r.at.max(r.confirmed_at.unwrap_or(0.0));
            if replay && status != AgentState::Idle && now - seen > Self::REPLAY_MAX_AGE {
                // A line with no time is never trusted; anything else waits
                // for the probe to say whether its agent is still there.
                if r.at == 0.0 {
                    status = AgentState::Idle;
                } else {
                    entry.age_on_probe = true;
                }
            }
            match status {
                AgentState::NeedsAttention => {
                    entry
                        .waiting_loops
                        .insert(r.loop_id.clone().unwrap_or_else(|| "main".into()));
                }
                AgentState::Running if previous == Some(AgentState::NeedsAttention) => {
                    // A tool call resolves only its own loop's prompt; a
                    // report with no loop (a new prompt) resolves them all.
                    match &r.loop_id {
                        Some(l) => {
                            entry.waiting_loops.remove(l);
                        }
                        None => entry.waiting_loops.clear(),
                    }
                    if !entry.waiting_loops.is_empty() {
                        status = AgentState::NeedsAttention;
                    }
                }
                _ => entry.waiting_loops.clear(),
            }
            let old = entry.agent.take();
            let keep = |new: Option<String>, old: Option<String>| new.or(old);
            let session = r.session.clone().filter(|s| valid_session_id(s));
            entry.agent = Some(PaneAgent {
                harness: r.harness.clone(),
                state: status,
                session: keep(session, old.as_ref().and_then(|a| a.session.clone())),
                cwd: keep(r.cwd.clone(), old.as_ref().and_then(|a| a.cwd.clone())),
                config: keep(
                    r.config.clone(),
                    old.as_ref().and_then(|a| a.config.clone()),
                ),
                updated: seen,
            });
            if !replay
                && status == AgentState::NeedsAttention
                && r.state == AgentState::NeedsAttention
                && !within(entry.last_attention_at, r.at)
            {
                raised = true;
                entry.last_attention_at = Some(r.at);
            }
            if !replay
                && status == AgentState::Idle
                && previous == Some(AgentState::Running)
                && !within(entry.last_finished_at, r.at)
            {
                finished = true;
                entry.last_finished_at = Some(r.at);
            }
        }
        ApplyResult {
            accepted: true,
            previous,
            state: entry.status(),
            raised_attention: raised,
            finished,
        }
    }

    /// One probe reading. `None`: the pane is not probed, or could not be
    /// read (never a miss). `Some("")`: the shell is at its prompt, a miss.
    /// Any other name, agent or not, is presence. `None` back: the board
    /// has never heard of the pane.
    pub fn observe_foreground(
        &mut self,
        pane: Id,
        command: Option<&str>,
        now: f64,
    ) -> Option<ApplyResult> {
        let entry = self.panes.get_mut(&pane)?;
        let previous = entry.status();
        let Some(command) = command else {
            // Not probed: nothing will ever confirm an old replayed state.
            if !entry.age_on_probe {
                return Some(ApplyResult::unchanged(previous));
            }
            entry.age_on_probe = false;
            entry.waiting_loops.clear();
            if let Some(a) = entry.agent.as_mut() {
                a.state = AgentState::Idle;
            }
            return Some(ApplyResult {
                accepted: true,
                state: entry.status(),
                ..ApplyResult::unchanged(previous)
            });
        };
        if !command.is_empty() {
            entry.misses = 0;
            entry.age_on_probe = false; // the agent (or its tool) is still there
            return Some(ApplyResult::unchanged(previous));
        }
        let Some(agent) = &entry.agent else {
            return Some(ApplyResult::unchanged(previous));
        };
        entry.misses += 1;
        let mut accepted = false;
        if entry.misses >= Self::PROBE_MISSES_TO_END {
            // Ended at `now`, so a report from before the agent died can't
            // bring it back.
            entry.latest = Some(AgentReport {
                pane,
                harness: agent.harness.clone(),
                state: AgentState::Ended,
                at: now,
                source: ReportSource::Terminal,
                confirmed_at: None,
                session: None,
                cwd: None,
                loop_id: None,
                config: None,
                message: None,
            });
            entry.agent = None;
            entry.misses = 0;
            entry.waiting_loops.clear();
            entry.age_on_probe = false;
            accepted = true;
        }
        Some(ApplyResult {
            accepted,
            state: entry.status(),
            ..ApplyResult::unchanged(previous)
        })
    }

    /// A finish seen outside the reports (a terminal notification or bell):
    /// true when the finished banner should be posted.
    pub fn note_finished(&mut self, pane: Id, at: f64) -> bool {
        let entry = self.panes.entry(pane).or_default();
        if within(entry.last_finished_at, at) {
            return false;
        }
        entry.last_finished_at = Some(at);
        true
    }

    pub fn clear(&mut self, pane: Id) {
        self.panes.remove(&pane);
    }

    /// Forgets every pane not in `keeping` (closed, or its project hibernated).
    pub fn prune(&mut self, keeping: &BTreeSet<Id>) {
        self.panes.retain(|id, _| keeping.contains(id));
    }

    pub fn status(&self, pane: Id) -> Option<&PaneAgent> {
        self.panes.get(&pane)?.agent.as_ref()
    }

    /// The report each pane with an agent was last decided by, oldest
    /// first: what a restarted server replays (`apply` with `replay`).
    pub fn latest(&self) -> Vec<AgentReport> {
        let mut kept: Vec<AgentReport> = self
            .panes
            .values()
            .filter(|e| e.agent.is_some())
            .filter_map(|e| e.latest.clone())
            .collect();
        kept.sort_by(|a, b| a.at.total_cmp(&b.at));
        kept
    }

    /// Every pane with an agent.
    pub fn all(&self) -> Vec<(Id, PaneAgent)> {
        self.panes
            .iter()
            .filter_map(|(id, e)| Some((*id, e.agent.clone()?)))
            .collect()
    }
}

fn within(last: Option<f64>, at: f64) -> bool {
    last.is_some_and(|l| (at - l).abs() <= AgentBoard::COLLAPSE_WINDOW)
}

/// A harness conversation id that can be typed into a shell as it is. It
/// starts with a letter or digit: after `--resume`, one starting with `-`
/// is read as a flag (Claude's `--resume [id]` takes its value optionally).
pub fn valid_session_id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The line that resumes a conversation in a pane's shell, or None when it
/// cannot be made safely. `set` pins an account's login, `unset` the
/// default one. Every part must be typeable and free of backslashes (inside
/// fish's single quotes `\'` and `\\` are escapes, so POSIX quoting would
/// not hold there); nothing is ever dropped to make a line, since a resume
/// in another folder or under another login finds no conversation.
pub fn resume_line(
    harness: &Harness,
    session: &str,
    cwd: &str,
    set: &[(String, String)],
    unset: &[String],
) -> Option<String> {
    start_line(harness, Some(session), cwd, set, unset)
}

/// `resume_line`, or with no `session` the line that starts the harness
/// afresh under the same login and in the same folder.
pub fn start_line(
    harness: &Harness,
    session: Option<&str>,
    cwd: &str,
    set: &[(String, String)],
    unset: &[String],
) -> Option<String> {
    let safe = |s: &str| typeable(s) && !s.contains('\\');
    if session.is_some_and(|s| !valid_session_id(s)) || !safe(cwd) {
        return None;
    }
    if !set.iter().all(|(k, v)| shell_name(k) && safe(v)) || !unset.iter().all(|k| shell_name(k)) {
        return None;
    }
    let resume = match (harness, session) {
        (Harness::Claude, Some(session)) => format!("claude --resume {}", quote(session)),
        (Harness::Codex, Some(session)) => format!("codex resume {}", quote(session)),
        (Harness::Claude, None) => "claude".to_owned(),
        (Harness::Codex, None) => "codex".to_owned(),
        (Harness::Other(_), _) => return None,
    };
    let mut assigns: Vec<_> = set.iter().collect();
    assigns.sort();
    let mut login: String = assigns
        .iter()
        .map(|(k, v)| format!("{k}={} ", quote(v)))
        .collect();
    let mut removals: Vec<_> = unset.iter().collect();
    removals.sort();
    removals.dedup();
    if !removals.is_empty() {
        login.push_str("env ");
        for k in removals {
            login.push_str(&format!("-u {k} "));
        }
    }
    Some(format!("cd {} && {login}{resume}", quote(cwd)))
}

/// Single-quoted for a POSIX shell (not safe for fish with a backslash in
/// `s`: `resume_line` refuses those).
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Text that can be typed into a pane without the line editor reading part
/// of it as keys: no C0, DEL or C1 control.
pub fn typeable(s: &str) -> bool {
    !s.chars().any(|c| {
        let c = c as u32;
        c < 0x20 || (0x7f..=0x9f).contains(&c)
    })
}

/// A name a POSIX shell accepts on the left of an assignment.
fn shell_name(k: &str) -> bool {
    let mut b = k.bytes();
    b.next()
        .is_some_and(|f| f == b'_' || f.is_ascii_alphabetic())
        && b.all(|c| c == b'_' || c.is_ascii_alphanumeric())
}
