//! `Busy`: which of some panes run a program in front of their shell, read
//! from each session's holder for this request alone. A pane whose front
//! cannot be read counts as busy, so nothing unforced ends it blind.

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::task::JoinSet;
use zetty_agent_core::busy::hands_off_quietly;
use zetty_agent_core::foreground::PaneForeground;
use zetty_agent_core::seams::Pane;
use zetty_model::{Elsewhere, Id};
use zetty_proto::Msg;

use crate::api::State;
use crate::holder_pane::HolderPane;

/// `{pane, command}` for every busy one of `panes` (full ids), with the
/// pane's short id, in the order asked. A hibernated pane, or one with no
/// session, is not busy. For a hibernate, an idle Claude with nothing of
/// its own running is not either: its conversation is handed off (B1).
pub async fn busy(state: &Arc<State>, panes: Vec<String>, hibernating: bool) -> Msg {
    let ws = state.workspace.workspace();
    let mut asks = JoinSet::new();
    let mut asked: Vec<Id> = Vec::new();
    for wanted in panes {
        let Some(id) = Id::parse(&wanted) else {
            continue;
        };
        let Some((project, _, pane)) = ws.find_pane(id) else {
            continue;
        };
        if project.hibernated || asked.contains(&id) {
            continue;
        }
        asked.push(id);
        // Its front cannot be read from here: busy, named where it lives.
        if let Some(e) = &pane.elsewhere {
            let place = match e {
                Elsewhere::Zmx { .. } => "in zmx",
                Elsewhere::App => "in the app",
            };
            asks.spawn(std::future::ready(Some((id, place.to_owned()))));
            continue;
        }
        if state.registry.get(&pane.session).is_none() {
            continue;
        }
        let handle = HolderPane {
            holders: state.registry.holders().to_path_buf(),
            session: pane.session.clone(),
        };
        let status = state.agents.state_of(id);
        asks.spawn_blocking(move || {
            let front = handle.foreground();
            let command = match &front {
                PaneForeground::Shell => return None,
                // Unreadable is busy (B2).
                PaneForeground::Unknown => "unknown".to_owned(),
                PaneForeground::Tool { name, .. } => name.clone(),
            };
            // `ps` is read only where it can change the answer.
            if hibernating && hands_off_quietly(&front, status, false) && !handle.detached_work() {
                return None;
            }
            Some((id, command))
        });
    }
    let mut found: Vec<(Id, String)> = Vec::new();
    while let Some(done) = asks.join_next().await {
        if let Ok(Some(one)) = done {
            found.push(one);
        }
    }
    // In the order asked (D10), not the order the holders answered in.
    found.sort_by_key(|(id, _)| asked.iter().position(|o| o == id));
    let busy: Vec<Value> = found
        .into_iter()
        .map(|(id, command)| json!({"pane": &id.to_string()[..8], "command": command}))
        .collect();
    Msg::BusyPanes { busy }
}
