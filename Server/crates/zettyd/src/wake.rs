//! `Wake`: a hibernated project's sessions start again, and each pane that
//! kept an agent's conversation gets it back: resumed, started afresh, or
//! (`shell`) forgotten.

use std::sync::Arc;

use zetty_model::handoff::{WakeChoice, wake_plan};
use zetty_model::{Edit, Id};
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;
use crate::recovery::{self, Resume};
use crate::{hibernate, sessions, transcripts};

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
    let ws = state.workspace.workspace();
    let Some(p) = ws.projects.iter().find(|p| p.id == id) else {
        return error(ErrorCode::NotFound, format!("no project {project}"));
    };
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
    // as each pane's line is typed.
    let records = hibernate::records_dir(&state.state_root);
    let handed_off: std::collections::HashSet<Id> = p
        .tabs
        .iter()
        .flat_map(|t| t.root.panes())
        .filter(|pane| {
            let kept = hibernate::load_for(&records, pane).is_some();
            if !kept || choice == WakeChoice::Shell {
                // Used now, or no handoff of this pane's conversation.
                hibernate::remove(&records, pane.id);
            }
            kept
        })
        .map(|pane| pane.id)
        .collect();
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
    let home = std::path::PathBuf::from(sessions::home());
    let mut typed = 0;
    for pane in agents {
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
        let Some(line) = line else {
            if handoff {
                hibernate::remove(&records, pane.id);
            }
            eprintln!(
                "zettyd: wake: pane {} keeps a conversation that cannot be started safely",
                pane.id
            );
            continue;
        };
        typed += 1;
        let holders = state.registry.holders().to_path_buf();
        let job = Resume {
            session: pane.session.clone(),
            line,
        };
        let records = records.clone();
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
