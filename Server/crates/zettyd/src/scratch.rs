//! Scratch panes on the server: throwaway terminals, each its own project
//! (gone with its last pane, never rebuilt after a reboot). One an app
//! makes is its client's (`Owner::Client`) and ends `owners::GRACE` after
//! that client is gone; one `zetty-rs scratch` makes is the server's and
//! ends at `ScratchClear`, or once it has sat with no view attached and its
//! shell in front for `IDLE_DETACHED`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use zetty_agent_core::busy::{BusyPane, refusal};
use zetty_agent_core::scratch::{IDLE_DETACHED, next_name};
use zetty_model::{Edit, Id, Owner};
use zetty_proto::{ErrorCode, Msg};

use crate::agents::{Front, front};
use crate::api::State;
use crate::registry::holder_call;
use crate::sessions;

const HOLDER_TIMEOUT: Duration = Duration::from_secs(2);

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

/// `Scratch`: a scratch project at the user's home with one pane.
pub async fn make(state: &Arc<State>, owner: Option<String>) -> Msg {
    let names: Vec<String> = state
        .workspace
        .workspace()
        .projects
        .iter()
        .filter(|p| p.scratch)
        .map(|p| p.name.clone())
        .collect();
    let edit = Edit::NewScratch {
        name: next_name(&names),
        root: sessions::home(),
        owner: owner.map_or(Owner::Server, Owner::Client),
    };
    match state
        .workspace
        .edit(&state.registry, &state.holder_exe, edit)
        .await
    {
        Ok((_, applied)) => match (applied.project, applied.created.first()) {
            (Some(project), Some(pane)) => Msg::ScratchMade {
                project: project.to_string(),
                pane: pane.id.to_string(),
            },
            _ => error(ErrorCode::Internal, "the scratch pane was not made"),
        },
        Err(e) => e,
    }
}

/// `ScratchClear`: every scratch project goes, unless one of their panes
/// runs something and `force` is not given.
pub async fn clear(state: &Arc<State>, force: bool) -> Msg {
    let ws = state.workspace.workspace();
    let scratch: Vec<&zetty_model::Project> = ws.projects.iter().filter(|p| p.scratch).collect();
    if !force {
        let panes: Vec<String> = scratch
            .iter()
            .flat_map(|p| p.tabs.iter().flat_map(|t| t.root.panes()))
            .map(|q| q.id.to_string())
            .collect();
        let busy = match crate::busy::busy(state, panes, false).await {
            Msg::BusyPanes { busy } => busy,
            other => return other,
        };
        let busy: Vec<BusyPane> = busy
            .iter()
            .map(|b| BusyPane {
                pane: b["pane"].as_str().unwrap_or_default().to_owned(),
                command: b["command"].as_str().unwrap_or_default().to_owned(),
            })
            .collect();
        if let Some(why) = refusal(&busy, false) {
            return error(ErrorCode::Refused, why);
        }
    }
    for p in &scratch {
        let edit = Edit::RemoveProject { project: p.id };
        if let Err(e) = state
            .workspace
            .edit(&state.registry, &state.holder_exe, edit)
            .await
        {
            // One already gone (its pane ended meanwhile) is cleared.
            if !matches!(
                &e,
                Msg::Error {
                    code: ErrorCode::NotFound,
                    ..
                }
            ) {
                return e;
            }
        }
    }
    Msg::Edited {
        seq: state.workspace.workspace().seq,
        applied: serde_json::json!({"removed": scratch.len()}),
    }
}

/// `IDLE_DETACHED`, or `ZETTY_SCRATCH_IDLE_SECS` for tests (debug builds
/// only).
fn idle_after() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(s) = std::env::var("ZETTY_SCRATCH_IDLE_SECS")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|s| *s > 0.0)
    {
        return Duration::from_secs_f64(s);
    }
    IDLE_DETACHED
}

/// Whether a server-owned scratch pane sits idle now: no view attached and
/// its shell in front. Unreadable, or a holder too old to count its
/// views, is not idle.
fn idle_now(holders: &std::path::Path, session: &str) -> bool {
    match holder_call(holders, session, Msg::Info, HOLDER_TIMEOUT) {
        Ok(Msg::InfoReply(info)) => {
            info.attached_views == Some(0) && matches!(front(&info), Front::Shell)
        }
        _ => false,
    }
}

/// Ends the server's scratch panes once they have been idle for
/// `IDLE_DETACHED`.
pub async fn run(state: Arc<State>) {
    let after = idle_after();
    let every = (after / 4).clamp(Duration::from_millis(250), Duration::from_secs(60));
    let mut since: HashMap<Id, Instant> = HashMap::new();
    loop {
        tokio::time::sleep(every).await;
        let ws = state.workspace.workspace();
        let panes: Vec<(Id, String)> = ws
            .projects
            .iter()
            .filter(|p| p.scratch && !p.hibernated)
            .flat_map(|p| p.tabs.iter().flat_map(|t| t.root.panes()))
            .filter(|q| q.owner == Owner::Server && q.elsewhere.is_none())
            .map(|q| (q.id, q.session.clone()))
            .collect();
        let holders = state.registry.holders().to_path_buf();
        let idle: Vec<Id> = tokio::task::spawn_blocking(move || {
            panes
                .into_iter()
                .filter(|(_, session)| idle_now(&holders, session))
                .map(|(id, _)| id)
                .collect()
        })
        .await
        .unwrap_or_default();
        since.retain(|id, _| idle.contains(id));
        let now = Instant::now();
        for id in idle {
            let first = *since.entry(id).or_insert(now);
            if now.duration_since(first) >= after {
                since.remove(&id);
                let _ = state
                    .workspace
                    .edit(
                        &state.registry,
                        &state.holder_exe,
                        Edit::ClosePane { pane: id },
                    )
                    .await;
            }
        }
    }
}
