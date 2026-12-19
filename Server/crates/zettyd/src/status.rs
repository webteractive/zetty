//! `GetStatus`: the workspace in the shape of the app's `StatusSnapshot`
//! (`Sources/ZettyCore/CLI/ControlProtocol.swift`), so `zetty status` reads
//! the same from either. View state the server does not have (the active
//! project and tab, focus, Spaces, tiles, layouts) is left out or false.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::task::JoinSet;
use zetty_model::agents::AgentState;
use zetty_model::{Id, Workspace};
use zetty_proto::Msg;

use crate::agents::{Front, front};
use crate::api::State;
use crate::registry::holder_call;

/// How long one holder gets to say what is in front of it.
const FRONT_TIMEOUT: Duration = Duration::from_secs(1);

/// The app's word for an agent state; an ended agent shows none.
fn agent_word(s: AgentState) -> Option<&'static str> {
    match s {
        AgentState::Running => Some("running"),
        AgentState::Idle => Some("idle"),
        AgentState::NeedsAttention => Some("needsAttention"),
        AgentState::Ended => None,
    }
}

/// The program in front of each live pane's session, asked of every
/// holder at once; a shell, or a holder that could not tell, names none.
async fn tools(state: &Arc<State>, ws: &Workspace) -> std::collections::HashMap<Id, String> {
    let mut asks = JoinSet::new();
    for (project, _, pane) in ws.panes() {
        if project.hibernated || state.registry.get(&pane.session).is_none() {
            continue;
        }
        let (holders, session, id) = (
            state.registry.holders().to_path_buf(),
            pane.session.clone(),
            pane.id,
        );
        asks.spawn_blocking(move || {
            (
                id,
                holder_call(&holders, &session, Msg::Info, FRONT_TIMEOUT),
            )
        });
    }
    let mut found = std::collections::HashMap::new();
    while let Some(Ok((id, answer))) = asks.join_next().await {
        if let Ok(Msg::InfoReply(info)) = answer
            && let Front::Program(Some(name)) = front(&info)
        {
            found.insert(id, name);
        }
    }
    found
}

pub async fn snapshot(state: &Arc<State>) -> Value {
    let ws = state.workspace.workspace();
    let tools = tools(state, &ws).await;
    let projects: Vec<Value> = ws
        .projects
        .iter()
        .map(|p| {
            let tabs: Vec<Value> = p
                .tabs
                .iter()
                .map(|t| {
                    let panes: Vec<Value> = t
                        .root
                        .panes()
                        .into_iter()
                        .map(|pane| {
                            let id = pane.id.to_string();
                            let live = !p.hibernated && state.registry.get(&pane.session).is_some();
                            let mut v = json!({
                                "id": &id[..8],
                                "cwd": pane.cwd,
                                "isFocused": false,
                                "live": live,
                            });
                            if let Some(tool) = tools.get(&pane.id) {
                                v["tool"] = json!(tool);
                            }
                            if let Some(word) = state.agents.state_of(pane.id).and_then(agent_word)
                            {
                                v["agentStatus"] = json!(word);
                            }
                            if let Some(handoff) =
                                crate::hibernate::pane_state(state, pane.id, p.hibernated)
                            {
                                v["handoff"] = json!(handoff);
                            }
                            if let Some(account) = &pane.account {
                                v["account"] = json!(account);
                            }
                            if let Some(e) = &pane.elsewhere {
                                v["elsewhere"] = json!(match e {
                                    zetty_model::Elsewhere::Zmx { .. } => "zmx",
                                    zetty_model::Elsewhere::App => "app",
                                });
                            }
                            v
                        })
                        .collect();
                    json!({"title": t.title, "isActive": false, "panes": panes})
                })
                .collect();
            let mut v = json!({
                "name": p.name,
                "id": p.id.to_string(),
                "isActive": false,
                "hibernated": p.hibernated,
                "tabs": tabs,
            });
            if let Some(source) = &p.clone_source {
                v["cloneOf"] = json!(source);
            }
            v
        })
        .collect();
    json!({"projects": projects, "spaces": []})
}
