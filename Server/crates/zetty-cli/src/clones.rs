//! `clone`, `update-clone`, `merge-clone` and `push-clone`; `remove-project`
//! hands a clone to the server's `RemoveClone`.

use zetty_model::{Project, Workspace};
use zetty_proto::Msg;
use zettyd::client::Conn;

use crate::client::{self, CliError, EXIT_ERROR, request, unexpected};
use crate::{drive, layout};

/// `clone`: the new clone's first pane.
pub fn clone(project: Option<&str>, name: Option<String>) -> Result<(Conn, String), CliError> {
    let mut sup = client::supervisor()?;
    let ws = drive::workspace(&mut sup)?;
    let source = layout::project(&ws, project)?;
    let req = Msg::Clone {
        project: source.id.to_string(),
        name,
    };
    match request(&mut sup, req)? {
        Msg::Cloned { pane, warning, .. } => {
            if let Some(w) = warning {
                eprintln!("zetty-rs: warning: {}", crate::output::printable(&w));
            }
            Ok((sup, crate::panes::short(&pane).to_owned()))
        }
        other => Err(unexpected(&other)),
    }
}

/// A clone by its project name ("api/fix"), or by its own name ("fix")
/// when exactly one clone has it.
fn find<'a>(ws: &'a Workspace, name: &str) -> Result<&'a Project, CliError> {
    if let Some(p) = ws
        .projects
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
    {
        return Ok(p);
    }
    let suffix = format!("/{}", name.to_lowercase());
    let found: Vec<&Project> = ws
        .projects
        .iter()
        .filter(|p| p.clone_source.is_some() && p.name.to_lowercase().ends_with(&suffix))
        .collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err(CliError::new(
            EXIT_ERROR,
            format!("no project named {name:?}"),
        )),
        many => Err(CliError::new(
            EXIT_ERROR,
            format!(
                "{} clones are called {name:?}: name one in full ({})",
                many.len(),
                many.iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

/// `update-clone`, `merge-clone` and `push-clone`: the server's one-line
/// summary.
pub fn sync(name: &str, verb: &str) -> Result<String, CliError> {
    let mut sup = client::supervisor()?;
    let ws = drive::workspace(&mut sup)?;
    let project = find(&ws, name)?.id.to_string();
    let req = match verb {
        "update" => Msg::UpdateClone { project },
        "merge" => Msg::MergeClone { project },
        _ => Msg::PushClone { project },
    };
    match request(&mut sup, req)? {
        Msg::CloneDone { message } => Ok(crate::output::printable_text(&message)),
        other => Err(unexpected(&other)),
    }
}

/// Removes a clone the busy check has let through.
pub fn remove(
    sup: &mut Conn,
    project: &Project,
    fetch: bool,
    discard: bool,
) -> Result<(), CliError> {
    let req = Msg::RemoveClone {
        project: project.id.to_string(),
        fetch,
        discard,
    };
    match request(sup, req)? {
        Msg::CloneDone { .. } => Ok(()),
        other => Err(unexpected(&other)),
    }
}
