//! Whether a destructive request may go ahead without `--force` (the app's
//! `BusyPaneGate`): the socket can never ask the person, so what is busy is
//! named back to the caller instead.

use zetty_model::agents::{AgentState, Harness, harness_from_name};

use crate::foreground::PaneForeground;

/// A pane with something running in front of its shell.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BusyPane {
    /// The pane's short id, as `status` shows it.
    pub pane: String,
    /// What runs in front; "unknown" when it could not be read.
    pub command: String,
}

/// The answer when what runs in the panes could not be read at all.
pub const UNREADABLE: &str =
    "could not read what is running in the panes — pass --force to close them anyway";

/// `None` to proceed; otherwise the error to answer with.
pub fn refusal(busy: &[BusyPane], force: bool) -> Option<String> {
    if busy.is_empty() || force {
        return None;
    }
    let one = busy.len() == 1;
    let list = busy
        .iter()
        .map(|b| format!("{} ({})", b.pane, b.command))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "{} busy {}: {list} — pass --force to close {} anyway",
        busy.len(),
        if one { "pane" } else { "panes" },
        if one { "it" } else { "them" }
    ))
}

/// The answer when a restart would interrupt an agent mid-turn.
pub fn agent_mid_turn(short: &str) -> String {
    format!("the agent in pane {short} is running a turn — pass --force to restart it anyway")
}

/// Whether a hibernate somebody asked for may end this pane without asking:
/// a Claude its hooks prove at rest, with nothing of its own still running,
/// whose conversation is handed off rather than lost. Not Codex: its one
/// hook cannot tell working from idle.
pub fn hands_off_quietly(
    front: &PaneForeground,
    status: Option<AgentState>,
    detached: bool,
) -> bool {
    let claude = matches!(front, PaneForeground::Tool { name, .. }
        if harness_from_name(name) == Some(Harness::Claude));
    claude && matches!(status, Some(AgentState::Idle | AgentState::NeedsAttention)) && !detached
}
