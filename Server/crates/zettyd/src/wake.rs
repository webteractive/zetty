//! `Wake`: a hibernated project's sessions start again, and each pane that
//! kept an agent's conversation gets it back: resumed, started afresh, or
//! (`shell`) forgotten.

use std::sync::Arc;

use zetty_model::{Edit, Id};
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;
use crate::recovery::{self, Resume};

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

pub async fn wake(state: &Arc<State>, project: &str, mode: &str) -> Msg {
    let resume = match mode {
        "resume" => Some(true),
        "fresh" => Some(false),
        "shell" => None,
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
    let edit = |e| state.workspace.edit(&state.registry, &state.holder_exe, e);
    if resume.is_none() {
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
    let Some(resume) = resume else {
        return Msg::Woke { agents: 0 };
    };
    let accounts = state.workspace.accounts().all();
    let mut typed = 0;
    for pane in agents {
        let Some(line) = recovery::line_for(&pane, &accounts, resume) else {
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
        // Typed once the new shell has drawn; the answer does not wait.
        tokio::task::spawn_blocking(move || {
            if let Err(why) = recovery::type_resume(&holders, &job) {
                eprintln!("zettyd: wake: {} left as a shell: {why}", job.session);
            }
        });
    }
    Msg::Woke { agents: typed }
}
