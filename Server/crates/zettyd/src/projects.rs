//! Opening a folder as a project, on this server's machine: the folder is
//! made (and `git init`ed) here, not where the client runs.

use std::path::Path;
use std::sync::Arc;

use zetty_model::{Edit, Owner};
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

/// Makes `path` (refusing one that is there) and runs `git init` in it.
fn make(path: &Path, git: bool) -> Result<(), Msg> {
    if path.symlink_metadata().is_ok() {
        return Err(error(
            ErrorCode::Exists,
            format!("{} already exists", path.display()),
        ));
    }
    std::fs::create_dir_all(path).map_err(|e| {
        error(
            ErrorCode::Internal,
            format!("could not make {}: {e}", path.display()),
        )
    })?;
    if git {
        let out = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(path)
            .output()
            .map_err(|e| error(ErrorCode::Internal, format!("could not run git: {e}")))?;
        if !out.status.success() {
            return Err(error(
                ErrorCode::Internal,
                format!(
                    "git init failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ),
            ));
        }
    }
    Ok(())
}

/// `OpenProject`: a project for the folder at `path` with one tab there.
pub async fn open(
    state: &Arc<State>,
    path: String,
    name: Option<String>,
    create: bool,
    git: bool,
) -> Msg {
    // As the app keeps it: no `.` or `..`, so its name is the folder's and
    // the clone guard sees the real folder.
    let path = zetty_model::paths::normalize(&path);
    let dir = Path::new(&path).to_path_buf();
    if !dir.is_absolute() {
        return error(
            ErrorCode::BadName,
            format!("{path} is not an absolute path"),
        );
    }
    let made = tokio::task::spawn_blocking({
        let dir = dir.clone();
        move || {
            if create {
                make(&dir, git)
            } else if dir.is_dir() {
                Ok(())
            } else {
                Err(error(
                    ErrorCode::NotFound,
                    format!("no folder {}", dir.display()),
                ))
            }
        }
    })
    .await;
    match made {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return e,
        Err(e) => return error(ErrorCode::Internal, e.to_string()),
    }
    let name = name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
        dir.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone())
    });
    let edit = |e| state.workspace.edit(&state.registry, &state.holder_exe, e);
    let project = match edit(Edit::NewProject {
        name,
        root: path.clone(),
        preserve: true,
        clone_source: None,
    })
    .await
    {
        Ok((_, applied)) => applied.project,
        Err(e) => return e,
    };
    let Some(project) = project else {
        return error(ErrorCode::Internal, "the new project has no id");
    };
    match edit(Edit::NewTab {
        project,
        cwd: path,
        owner: Owner::Server,
        account: None,
    })
    .await
    {
        Ok((_, applied)) => match applied.created.first() {
            Some(pane) => Msg::Opened {
                project: project.to_string(),
                pane: pane.id.to_string(),
            },
            None => error(ErrorCode::Internal, "the new tab has no pane"),
        },
        Err(e) => e,
    }
}
