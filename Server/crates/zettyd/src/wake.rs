//! `Wake`: a hibernated project's sessions start again, and each pane that
//! kept an agent's conversation gets it back: resumed, started afresh, or
//! (`shell`) forgotten.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use zetty_model::handoff::{WakeChoice, wake_plan};
use zetty_model::{Edit, Id};
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;
use crate::recovery::{self, Resume};
use zetty_agent_core::transcripts;

use crate::{hibernate, sessions};

/// One wake of a project at a time. A second that arrives while one runs
/// (`zetty-rs send` to two panes of a hibernated project) waits for it, then
/// finds the project awake and types nothing: both would otherwise type each
/// agent's resume line, the second into the agent the first started.
#[derive(Default)]
pub struct Wakes(Mutex<HashMap<Id, Arc<tokio::sync::Mutex<()>>>>);

impl Wakes {
    fn of(&self, project: Id) -> Arc<tokio::sync::Mutex<()>> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.entry(project).or_default().clone()
    }
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

pub async fn wake(state: &Arc<State>, project: &str, mode: &str) -> Msg {
    let choice = match mode {
        "resume" => WakeChoice::Resume,
        "fresh" => WakeChoice::Fresh,
        "shell" => WakeChoice::Shell,
        other => {
            return error(
                ErrorCode::Unsupported,
                format!("wake takes resume, fresh or shell, not {other:?}"),
            );
        }
    };
    let Some(id) = Id::parse(project) else {
        return error(ErrorCode::BadName, format!("not a project id: {project}"));
    };
    // A hibernate still writing its handoffs is called off instead.
    if state.hibernations.cancel(id) {
        return Msg::Woke { agents: 0 };
    }
    let lock = state.wakes.of(id);
    let (_waking, waited) = match lock.clone().try_lock_owned() {
        Ok(guard) => (guard, false),
        Err(_) => (lock.lock_owned().await, true),
    };
    let ws = state.workspace.workspace();
    let Some(p) = ws.projects.iter().find(|p| p.id == id) else {
        return error(ErrorCode::NotFound, format!("no project {project}"));
    };
    if !p.hibernated && waited {
        // Woken by the wake this one waited for.
        return Msg::Woke { agents: 0 };
    }
    if !p.hibernated {
        return error(
            ErrorCode::Unsupported,
            format!("{} is not hibernated", p.name),
        );
    }
    let agents: Vec<_> = p
        .tabs
        .iter()
        .flat_map(|t| t.root.panes())
        .filter(|pane| pane.agent.is_some())
        .cloned()
        .collect();
    for pane in &agents {
        state.agents.forget(pane.id);
    }
    // A pane's handoff is used once: shell drops them all now, the others
    // as each pane's line is typed. Files: off the async threads.
    let records = hibernate::records_dir(&state.state_root);
    let handed_off: HashSet<Id> = {
        let (records, panes): (_, Vec<_>) = (
            records.clone(),
            p.tabs
                .iter()
                .flat_map(|t| t.root.panes())
                .cloned()
                .collect(),
        );
        let shell = choice == WakeChoice::Shell;
        match tokio::task::spawn_blocking(move || {
            panes
                .iter()
                .filter(|pane| {
                    let kept = hibernate::load_for(&records, pane).is_some();
                    if !kept || shell {
                        // Used now, or no handoff of this pane's conversation.
                        hibernate::remove(&records, pane.id);
                    }
                    kept
                })
                .map(|pane| pane.id)
                .collect()
        })
        .await
        {
            Ok(ids) => ids,
            Err(e) => return error(ErrorCode::Internal, e.to_string()),
        }
    };
    let edit = |e| state.workspace.edit(&state.registry, &state.holder_exe, e);
    if choice == WakeChoice::Shell {
        for pane in &agents {
            if let Err(e) = edit(Edit::SetAgent {
                pane: pane.id,
                agent: None,
            })
            .await
            {
                return e;
            }
        }
    }
    if let Err(e) = edit(Edit::SetHibernated {
        project: id,
        hibernated: false,
    })
    .await
    {
        return e;
    }
    if choice == WakeChoice::Shell {
        return Msg::Woke { agents: 0 };
    }
    let accounts = state.workspace.accounts().all();
    // Whether each handed-off conversation is still there: reading
    // transcript stores, off the async threads.
    let lines = match tokio::task::spawn_blocking(move || {
        let home = std::path::PathBuf::from(sessions::home());
        agents
            .into_iter()
            .map(|pane| {
                let handoff = handed_off.contains(&pane.id);
                let line = if handoff {
                    let exists = pane
                        .agent
                        .as_ref()
                        .is_some_and(|a| transcripts::conversation_exists(&home, a, &accounts));
                    wake_plan(
                        choice,
                        exists,
                        recovery::line_for(&pane, &accounts, true),
                        recovery::line_for(&pane, &accounts, false),
                    )
                } else {
                    recovery::line_for(&pane, &accounts, choice == WakeChoice::Resume)
                };
                (pane, handoff, line)
            })
            .collect::<Vec<_>>()
    })
    .await
    {
        Ok(lines) => lines,
        Err(e) => return error(ErrorCode::Internal, e.to_string()),
    };
    let mut typed = 0;
    for (pane, handoff, line) in lines {
        let records = records.clone();
        let Some(line) = line else {
            eprintln!(
                "zettyd: wake: pane {} keeps a conversation that cannot be started safely",
                pane.id
            );
            if handoff {
                tokio::task::spawn_blocking(move || hibernate::remove(&records, pane.id));
            }
            continue;
        };
        typed += 1;
        let holders = state.registry.holders().to_path_buf();
        let job = Resume {
            session: pane.session.clone(),
            line,
        };
        // Typed once the new shell has drawn; the answer does not wait.
        tokio::task::spawn_blocking(move || {
            if let Err(why) = recovery::type_resume(&holders, &job) {
                eprintln!("zettyd: wake: {} left as a shell: {why}", job.session);
            }
            if handoff {
                hibernate::remove(&records, pane.id);
            }
        });
    }
    Msg::Woke { agents: typed }
}
