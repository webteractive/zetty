//! The agent in each pane: reports from its hooks and probes of the pane's
//! foreground program, folded into one status per pane. Ported from the
//! app's `AgentStatusBoard` (`.hydra/rules/agent-detection.md`); the resume
//! line is the app's `RestartRecovery.resumeCommand`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::Id;

/// A running or waiting status this old (from its last report) is trusted
/// only while the agent is still in front.
pub const STALE_SECS: f64 = 15.0 * 60.0;
/// Probes in a row that find no program in front before the agent is ended.
pub const MISSES_TO_END: u8 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Harness {
    Claude,
    Codex,
    Other(String),
}

impl From<String> for Harness {
    fn from(s: String) -> Harness {
        match s.as_str() {
            "claude" => Harness::Claude,
            "codex" => Harness::Codex,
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

/// One report from a pane's agent (a hook firing).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentReport {
    pub pane: Id,
    pub harness: Harness,
    pub state: AgentState,
    /// When it happened, in Unix seconds with a fraction.
    pub at: f64,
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

/// What clients are shown for a pane's agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaneAgent {
    pub harness: Harness,
    pub state: AgentState,
    /// The harness's own conversation id, safe to type into a shell.
    pub session: Option<String>,
    pub cwd: Option<String>,
    pub config: Option<String>,
    /// When the status was last reported or decided.
    pub updated: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatusChange {
    pub pane: Id,
    pub agent: PaneAgent,
}

struct Entry {
    agent: PaneAgent,
    waiting_loop: Option<String>,
    misses: u8,
}

#[derive(Default)]
pub struct AgentBoard {
    panes: HashMap<Id, Entry>,
}

impl AgentBoard {
    /// Folds a report in; returns the new status if anything shown changed.
    pub fn report(&mut self, r: AgentReport, now: f64) -> Option<StatusChange> {
        // No report is newer than its arrival: a clock running ahead would
        // otherwise pin the pane until its agent exited.
        let at = r.at.min(now);
        let session = r.session.filter(|s| valid_session_id(s));
        let entry = match self.panes.get_mut(&r.pane) {
            Some(e) => {
                if at < e.agent.updated {
                    return None;
                }
                // A prompt stays until the loop that asked moves on.
                if e.agent.state == AgentState::NeedsAttention
                    && let (Some(waiting), Some(from)) = (&e.waiting_loop, &r.loop_id)
                    && waiting != from
                {
                    return None;
                }
                e
            }
            None => self.panes.entry(r.pane).or_insert(Entry {
                agent: PaneAgent {
                    harness: r.harness.clone(),
                    state: r.state,
                    session: None,
                    cwd: None,
                    config: None,
                    updated: at,
                },
                waiting_loop: None,
                misses: 0,
            }),
        };
        let before = shown(&entry.agent);
        entry.agent.harness = r.harness;
        entry.agent.state = r.state;
        entry.agent.updated = at;
        if session.is_some() {
            entry.agent.session = session;
        }
        if r.cwd.is_some() {
            entry.agent.cwd = r.cwd;
        }
        if r.config.is_some() {
            entry.agent.config = r.config;
        }
        entry.waiting_loop = (r.state == AgentState::NeedsAttention)
            .then_some(r.loop_id)
            .flatten();
        entry.misses = 0;
        changed(r.pane, before, &entry.agent)
    }

    /// Folds in whether a program other than the shell is in front of the
    /// pane's terminal (the agent, or a tool it runs, counts as presence).
    pub fn probe(&mut self, pane: Id, agent_in_front: bool, now: f64) -> Option<StatusChange> {
        let entry = self.panes.get_mut(&pane)?;
        if entry.agent.state == AgentState::Ended {
            return None;
        }
        if agent_in_front {
            entry.misses = 0;
            return None;
        }
        let before = shown(&entry.agent);
        entry.misses = entry.misses.saturating_add(1);
        let stale = now - entry.agent.updated > STALE_SECS
            && matches!(
                entry.agent.state,
                AgentState::Running | AgentState::NeedsAttention
            );
        if entry.misses >= MISSES_TO_END {
            // Outranks every report written before now.
            entry.agent.state = AgentState::Ended;
            entry.agent.updated = now;
            entry.waiting_loop = None;
        } else if stale {
            entry.agent.state = AgentState::Idle;
            entry.waiting_loop = None;
        }
        changed(pane, before, &entry.agent)
    }

    pub fn status(&self, pane: Id) -> Option<PaneAgent> {
        self.panes.get(&pane).map(|e| e.agent.clone())
    }

    pub fn all(&self) -> impl Iterator<Item = (Id, &PaneAgent)> {
        self.panes.iter().map(|(id, e)| (*id, &e.agent))
    }

    /// Drops a pane that is gone.
    pub fn forget(&mut self, pane: Id) {
        self.panes.remove(&pane);
    }
}

fn shown(a: &PaneAgent) -> (Harness, AgentState, Option<String>) {
    (a.harness.clone(), a.state, a.session.clone())
}

fn changed(
    pane: Id,
    before: (Harness, AgentState, Option<String>),
    now: &PaneAgent,
) -> Option<StatusChange> {
    (before != shown(now)).then(|| StatusChange {
        pane,
        agent: now.clone(),
    })
}

/// A harness conversation id that can be typed into a shell as it is.
pub fn valid_session_id(s: &str) -> bool {
    (1..=128).contains(&s.len())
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
