//! Panes owned by a client (scratch panes, or panes of a project that does
//! not keep its sessions) end once that client has been gone for a grace
//! period. A client is its `Claim` token: any connection that claims it
//! keeps it present, and a reconnect within the grace keeps its panes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zetty_model::{Edit, Owner};

use crate::api::State;

/// How long a client may be gone before its panes end.
pub const GRACE: Duration = Duration::from_secs(30);

pub fn grace() -> Duration {
    std::env::var("ZETTY_OWNER_GRACE_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(GRACE)
}

#[derive(Default)]
struct Presence {
    connections: usize,
    /// Bumped on every claim and release, so a grace timer can tell whether
    /// the client came back while it slept.
    generation: u64,
}

pub struct Owners {
    clients: Mutex<HashMap<String, Presence>>,
    grace: Duration,
}

impl Owners {
    pub fn new(grace: Duration) -> Owners {
        Owners {
            clients: Mutex::new(HashMap::new()),
            grace,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Presence>> {
        self.clients.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn claim(&self, token: &str) {
        let mut clients = self.lock();
        let p = clients.entry(token.to_owned()).or_default();
        p.connections += 1;
        p.generation += 1;
    }

    /// A connection that claimed `token` has closed.
    pub fn release(&self, state: &Arc<State>, token: &str) {
        let generation = {
            let mut clients = self.lock();
            let p = clients.entry(token.to_owned()).or_default();
            p.connections = p.connections.saturating_sub(1);
            p.generation += 1;
            if p.connections > 0 {
                return;
            }
            p.generation
        };
        self.expire_later(state, token.to_owned(), generation);
    }

    /// Starts the grace period for every client that owns panes but has no
    /// connection: at start-up, none has reconnected yet.
    pub fn expire_unclaimed(&self, state: &Arc<State>, tokens: impl IntoIterator<Item = String>) {
        for token in tokens {
            let generation = {
                let mut clients = self.lock();
                let p = clients.entry(token.clone()).or_default();
                if p.connections > 0 {
                    continue;
                }
                p.generation
            };
            self.expire_later(state, token, generation);
        }
    }

    fn expire_later(&self, state: &Arc<State>, token: String, generation: u64) {
        let (state, grace) = (state.clone(), self.grace);
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            let still_gone = state
                .owners
                .lock()
                .get(&token)
                .is_some_and(|p| p.connections == 0 && p.generation == generation);
            if still_gone {
                state.owners.lock().remove(&token);
                close_owned(&state, &token).await;
            }
        });
    }
}

/// Closes every pane `token` owns, one edit each, so subscribers see them go.
async fn close_owned(state: &Arc<State>, token: &str) {
    let owner = Owner::Client(token.to_owned());
    let ws = state.workspace.workspace().await;
    let panes: Vec<_> = ws
        .panes()
        .filter(|(_, _, p)| p.owner == owner)
        .map(|(_, _, p)| p.id)
        .collect();
    for pane in panes {
        let _ = state
            .workspace
            .edit(&state.registry, &state.holder_exe, Edit::ClosePane { pane })
            .await;
    }
}

/// The client tokens that own panes in a workspace.
pub fn owning_tokens(ws: &zetty_model::Workspace) -> Vec<String> {
    let mut tokens: Vec<String> = ws
        .panes()
        .filter_map(|(_, _, p)| match &p.owner {
            Owner::Client(t) => Some(t.clone()),
            Owner::Server => None,
        })
        .collect();
    tokens.sort();
    tokens.dedup();
    tokens
}
