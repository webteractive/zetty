//! `Busy`: which of some panes run a program in front of their shell, read
//! from each session's holder for this request alone. A pane whose front
//! cannot be read counts as busy, so nothing unforced ends it blind.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::task::JoinSet;
use zetty_model::{Elsewhere, Id};
use zetty_proto::Msg;

use crate::agents::{Front, front};
use crate::api::State;
use crate::registry::holder_call;

/// How long one holder gets to answer.
const READ_TIMEOUT: Duration = Duration::from_secs(1);

/// `{pane, command}` for every busy one of `panes` (full ids), with the
/// pane's short id. A hibernated pane, or one with no session, is not busy.
pub async fn busy(state: &Arc<State>, panes: Vec<String>) -> Msg {
    let ws = state.workspace.workspace();
    let mut asks = JoinSet::new();
    for wanted in panes {
        let Some(id) = Id::parse(&wanted) else {
            continue;
        };
        let Some((project, _, pane)) = ws.find_pane(id) else {
            continue;
        };
        if project.hibernated {
            continue;
        }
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
        let (holders, session) = (state.registry.holders().to_path_buf(), pane.session.clone());
        asks.spawn_blocking(move || {
            let command = match holder_call(&holders, &session, Msg::Info, READ_TIMEOUT) {
                Ok(Msg::InfoReply(info)) => match front(&info) {
                    Front::Shell => None,
                    Front::Program(Some(name)) => Some(name),
                    Front::Program(None) | Front::Unknown => Some("unknown".to_owned()),
                },
                _ => Some("unknown".to_owned()),
            };
            command.map(|c| (id, c))
        });
    }
    let mut found: Vec<(Id, String)> = Vec::new();
    while let Some(done) = asks.join_next().await {
        if let Ok(Some(one)) = done {
            found.push(one);
        }
    }
    // In the workspace's order, not the order the holders answered in.
    let order: Vec<Id> = ws.panes().map(|(_, _, p)| p.id).collect();
    found.sort_by_key(|(id, _)| order.iter().position(|o| o == id));
    let busy: Vec<Value> = found
        .into_iter()
        .map(|(id, command)| json!({"pane": &id.to_string()[..8], "command": command}))
        .collect();
    Msg::BusyPanes { busy }
}
