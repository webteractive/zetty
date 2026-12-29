//! Switching a project over from the app and back: `ImportProject` and
//! `ExportProject`, in the app's format (zetty-model's `app_format`).

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;
use zetty_model::app_format::{self, AppProject};
use zetty_model::{Edit, Elsewhere, Id};
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

async fn edit(state: &Arc<State>, edit: Edit) -> Result<zetty_model::Applied, Msg> {
    state
        .workspace
        .edit(&state.registry, &state.holder_exe, edit)
        .await
        .map(|(_, applied)| applied)
}

/// The app's project, with each named pane's place, as the server's.
fn parse(
    project: Value,
    elsewhere: Value,
    client: Option<&str>,
) -> Result<zetty_model::Project, Msg> {
    let app: AppProject = serde_json::from_value(project)
        .map_err(|e| error(ErrorCode::Unsupported, format!("not an app project: {e}")))?;
    let named: BTreeMap<String, Elsewhere> = match elsewhere {
        Value::Null => BTreeMap::new(),
        v => serde_json::from_value(v)
            .map_err(|e| error(ErrorCode::Unsupported, format!("not a pane map: {e}")))?,
    };
    let surfaces: Vec<Id> = app_format::surfaces(&app)
        .iter()
        .filter_map(|s| app_format::id_of(s).ok())
        .collect();
    let mut marks = BTreeMap::new();
    for (pane, place) in named {
        match app_format::id_of(&pane) {
            Ok(id) if surfaces.contains(&id) => {
                marks.insert(id, place);
            }
            _ => {
                return Err(error(
                    ErrorCode::NotFound,
                    format!("no pane {pane} in {}", app.name),
                ));
            }
        }
    }
    app_format::import(&app, &marks, client).map_err(|e| error(ErrorCode::Unsupported, e))
}

pub async fn import(
    state: &Arc<State>,
    project: Value,
    elsewhere: Value,
    client: Option<String>,
) -> Msg {
    match parse(project, elsewhere, client.as_deref()) {
        Ok(project) => applied(state, Edit::ImportProject { project }).await,
        Err(m) => m,
    }
}

/// `ReplaceProject`: the switched project's layout again; no session
/// starts or ends.
pub async fn replace(
    state: &Arc<State>,
    project: Value,
    elsewhere: Value,
    client: Option<String>,
) -> Msg {
    match parse(project, elsewhere, client.as_deref()) {
        Ok(mut project) => {
            if state
                .owns_hibernation
                .load(std::sync::atomic::Ordering::SeqCst)
                && let Some(ours) = state
                    .workspace
                    .workspace()
                    .projects
                    .iter()
                    .find(|p| p.id == project.id)
            {
                project.hibernated = ours.hibernated;
            }
            applied(state, Edit::ReplaceProject { project }).await
        }
        Err(m) => m,
    }
}

async fn applied(state: &Arc<State>, edit: Edit) -> Msg {
    match state
        .workspace
        .edit(&state.registry, &state.holder_exe, edit)
        .await
    {
        Ok((seq, applied)) => Msg::Edited {
            seq,
            applied: serde_json::to_value(applied).unwrap_or_default(),
        },
        Err(m) => m,
    }
}

pub async fn export(state: &Arc<State>, project: &str, release: bool) -> Msg {
    let Some(id) = Id::parse(project) else {
        return error(ErrorCode::BadName, format!("not a project id: {project}"));
    };
    let exported = if release {
        match edit(state, Edit::ReleaseProject { project: id }).await {
            Ok(applied) => match applied.released {
                Some(p) => app_format::export(&p),
                None => return error(ErrorCode::Internal, "the release took out no project"),
            },
            Err(m) => return m,
        }
    } else {
        match state.workspace.workspace().project(id) {
            Some(p) => app_format::export(p),
            None => return error(ErrorCode::NotFound, format!("no project {project}")),
        }
    };
    match serde_json::to_value(exported) {
        Ok(project) => Msg::Exported { project },
        Err(e) => error(ErrorCode::Internal, e.to_string()),
    }
}
