//! Hibernate handoffs: before a project is put away, each agent compacts its
//! own conversation into a summary a fresh agent can pick up, and the wake
//! resumes it with a line that says so. The app's `HandoffCompaction`,
//! `HibernationPreparation`, `HandoffConversation` and `HandoffWake`
//! (`.hydra/rules/hibernation-handoffs.md`).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Id;
use crate::agents::{AgentInfo, Harness, quote};

/// The handoff Claude is asked for. One line: a newline would submit half
/// of it, and past 500 characters a paste turns into a `[Pasted text]`
/// chip. The mod types the same words (`HANDOFF_INSTRUCTIONS`).
const INSTRUCTIONS: &str = "Write this summary as a handoff for a fresh agent that picks this work up \
later and remembers nothing: the goal; what is done; the current state, naming every file that \
matters by its full path; decisions made and why; open questions; the next steps; and anything \
the person asked you to remember. Leave out passwords, keys, tokens and other secrets.";

/// The first message of a woken conversation.
pub const WAKE_LINE: &str = "This project was hibernated and you are picking it up again from the \
summary above. Tell the person in a sentence or two where things stand, then wait for them.";

/// What to type to have the harness compact its conversation (without the
/// Enter); `None` for a harness that cannot. Codex's `/compact` takes no
/// instructions.
pub fn compaction_line(harness: &Harness) -> Option<String> {
    match harness {
        Harness::Claude => Some(format!("/compact {INSTRUCTIONS}")),
        Harness::Codex => Some("/compact".to_owned()),
        Harness::Other(_) => None,
    }
}

fn json_lines<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = Value> + 'a {
    text.lines()
        .filter(move |l| l.contains(word))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
}

fn is_marker(v: &Value, harness: &Harness) -> bool {
    match harness {
        Harness::Claude => v["type"] == "system" && v["subtype"] == "compact_boundary",
        Harness::Codex => v["type"] == "compacted",
        Harness::Other(_) => false,
    }
}

/// Whether transcript text appended since the request holds the harness's
/// compaction marker. The request itself is not one.
pub fn has_compacted(harness: &Harness, appended: &str) -> bool {
    json_lines(appended, "compact").any(|v| is_marker(&v, harness))
}

/// False when the transcript's last compaction has no agent reply after it:
/// it is a handoff already, and asking again only gets "Not enough
/// messages to compact".
pub fn needs_compaction(harness: &Harness, tail: &str) -> bool {
    let lines: Vec<&str> = tail.lines().collect();
    let last = lines.iter().rposition(|l| {
        l.contains("compact")
            && serde_json::from_str::<Value>(l).is_ok_and(|v| is_marker(&v, harness))
    });
    match last {
        None => true,
        Some(i) => has_reply(harness, &lines[i + 1..].join("\n")),
    }
}

/// Whether the agent has said anything: a cleared or brand-new chat has
/// nothing to hand off. Judged by the agent's reply, not the person's
/// (after `/clear` Claude writes `user` lines).
pub fn has_reply(harness: &Harness, transcript: &str) -> bool {
    json_lines(transcript, "assistant").any(|v| match harness {
        Harness::Claude => v["type"] == "assistant",
        Harness::Codex => v["type"] == "response_item" && v["payload"]["role"] == "assistant",
        Harness::Other(_) => false,
    })
}

/// Claude's latest `ai-title` for the conversation.
pub fn title(harness: &Harness, tail: &str) -> Option<String> {
    if *harness != Harness::Claude {
        return None;
    }
    tail.lines()
        .rev()
        .filter(|l| l.contains("ai-title"))
        .find_map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            if v["type"] != "ai-title" {
                return None;
            }
            let t = v["aiTitle"].as_str()?.trim();
            (!t.is_empty()).then(|| t.to_owned())
        })
}

/// How one pane's handoff ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneResult {
    Compacted,
    /// Nothing to hand off (no transcript, no reply yet): not a failure.
    Skipped,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every agent is done; these compacted (and get records).
    PutAway(BTreeSet<Id>),
    LeftAwake {
        pane: Id,
        reason: String,
    },
}

/// A project on its way to hibernating: the panes it had when asked, and
/// the agent panes still being waited on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preparation {
    pub project: Id,
    pub panes: BTreeSet<Id>,
    pub awaiting: BTreeSet<Id>,
    pub compacted: BTreeSet<Id>,
}

impl Preparation {
    pub fn new(project: Id, panes: BTreeSet<Id>, awaiting: BTreeSet<Id>) -> Preparation {
        Preparation {
            project,
            panes,
            awaiting,
            compacted: BTreeSet::new(),
        }
    }

    /// Whether the project still has the panes it had: one added or closed
    /// since ends the attempt.
    pub fn describes(&self, current: &BTreeSet<Id>) -> bool {
        *current == self.panes
    }

    pub fn is_writing(&self, pane: Id) -> bool {
        self.awaiting.contains(&pane) || self.compacted.contains(&pane)
    }

    /// One pane is done. A failure ends it at once; the last pane puts the
    /// project away. A pane not waited on (or already done) changes nothing.
    pub fn finish(&mut self, pane: Id, result: &PaneResult) -> Option<Outcome> {
        if !self.awaiting.remove(&pane) {
            return None;
        }
        match result {
            PaneResult::Failed(reason) => {
                return Some(Outcome::LeftAwake {
                    pane,
                    reason: reason.clone(),
                });
            }
            PaneResult::Compacted => {
                self.compacted.insert(pane);
            }
            PaneResult::Skipped => {}
        }
        self.awaiting
            .is_empty()
            .then(|| Outcome::PutAway(self.compacted.clone()))
    }
}

/// What a hibernated pane's handoff keeps, on disk from put-away until it
/// wakes: the conversation to resume and what to show for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HandoffRecord {
    pub pane: Id,
    pub project: Id,
    pub agent: AgentInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Seconds since 1970.
    pub requested_at: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeChoice {
    Resume,
    Fresh,
    Shell,
}

/// The line a handed-off pane wakes with, or `None` for a plain shell.
/// `resume` and `fresh` are the pane's resume and start lines under its
/// login. No resume line (a harness that cannot, a bad session id) is a
/// plain shell, gone or not; a conversation that is gone starts afresh.
pub fn wake_plan(
    choice: WakeChoice,
    conversation_exists: bool,
    resume: Option<String>,
    fresh: Option<String>,
) -> Option<String> {
    match choice {
        WakeChoice::Shell => None,
        WakeChoice::Fresh => fresh,
        WakeChoice::Resume => {
            let resume = resume?;
            if conversation_exists {
                Some(format!("{resume} {}", quote(WAKE_LINE)))
            } else {
                fresh
            }
        }
    }
}
