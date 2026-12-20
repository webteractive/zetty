//! Tabs, splits and projects: `new-tab`, `split`, `break`, `add-project`
//! and `new-project`, each printing the pane it made or moved.

use serde_json::json;
use zetty_model::{Owner, Workspace};
use zetty_proto::Msg;
use zettyd::client::Conn;

use crate::client::{self, CliError, EXIT_ERROR, request, unexpected};
use crate::drive::{self, PaneArgs};
use crate::panes;

fn edit(sup: &mut Conn, e: serde_json::Value) -> Result<serde_json::Value, CliError> {
    match request(sup, Msg::Edit { edit: e })? {
        Msg::Edited { applied, .. } => Ok(applied),
        other => Err(unexpected(&other)),
    }
}

fn created(applied: &serde_json::Value) -> Result<String, CliError> {
    applied["created"][0]["id"]
        .as_str()
        .map(|id| panes::short(id).to_owned())
        .ok_or_else(|| CliError::new(EXIT_ERROR, "the server made no pane"))
}

/// The account id `name` is (any case), `None` for the default login.
fn account(sup: &mut Conn, name: Option<&str>) -> Result<Option<String>, CliError> {
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    if name.eq_ignore_ascii_case("default") {
        return Ok(None);
    }
    let accounts = match request(sup, Msg::GetAccounts)? {
        Msg::Accounts { accounts } => accounts,
        other => return Err(unexpected(&other)),
    };
    let list = accounts.as_array().cloned().unwrap_or_default();
    let found = list.iter().find(|a| {
        a["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
            || a["id"].as_str() == Some(name)
    });
    match found.and_then(|a| a["id"].as_str()) {
        Some(id) => Ok(Some(id.to_owned())),
        None => {
            let known: Vec<&str> = list.iter().filter_map(|a| a["name"].as_str()).collect();
            Err(CliError::new(
                EXIT_ERROR,
                if known.is_empty() {
                    format!("no account named {name:?}: no accounts are configured")
                } else {
                    format!(
                        "no account named {name:?}: known accounts: {}",
                        known.join(", ")
                    )
                },
            ))
        }
    }
}

/// Asks the attached app to show `pane` (its short id, which the app's
/// own ids start with), as `focus --pane ID` does, so the app runs the
/// same verb; without an app that is a warning.
pub fn focus(sup: &mut Conn, pane: &str) {
    let req = Msg::AppRequest {
        verb: "focus".into(),
        args: json!({ "argv": ["--pane", pane] }),
    };
    if let Err(e) = crate::window::wait_for_the_app(sup).and_then(|()| request(sup, req)) {
        eprintln!(
            "zetty-rs: warning: not focused: {}",
            crate::output::printable(&e.message)
        );
    }
}

/// The project whose id is `name`, else the one named `name` (any case);
/// two or more of that name are an error listing each with its id, never
/// the first of them.
pub fn by_name<'a>(
    ws: &'a Workspace,
    name: &str,
) -> Result<Option<&'a zetty_model::Project>, CliError> {
    if let Some(p) = ws.projects.iter().find(|p| p.id.to_string() == name) {
        return Ok(Some(p));
    }
    let found: Vec<_> = ws
        .projects
        .iter()
        .filter(|p| p.name.eq_ignore_ascii_case(name))
        .collect();
    match found.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        many => Err(CliError::new(
            EXIT_ERROR,
            format!(
                "{} projects are named {name:?}: name one by its id ({})",
                many.len(),
                many.iter()
                    .map(|p| format!("{} in {}", p.id, p.root))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

/// The project `name` names (`by_name`), else the one `$ZETTY_PANE` is
/// in, else the only one.
pub fn project<'a>(
    ws: &'a Workspace,
    name: Option<&str>,
) -> Result<&'a zetty_model::Project, CliError> {
    if let Some(name) = name {
        return by_name(ws, name)?
            .ok_or_else(|| CliError::new(EXIT_ERROR, format!("no project named {name:?}")));
    }
    if client::is_local()
        && let Ok(here) = std::env::var("ZETTY_PANE")
        && let Some((p, _, _)) = ws.panes().find(|(_, _, pane)| pane.id.to_string() == here)
    {
        return Ok(p);
    }
    match ws.projects.as_slice() {
        [one] => Ok(one),
        [] => Err(CliError::new(
            EXIT_ERROR,
            "no projects yet: add one with zetty-rs add-project PATH",
        )),
        _ => Err(CliError::new(
            EXIT_ERROR,
            "which project? name one with --project NAME",
        )),
    }
}

pub fn new_tab(name: Option<&str>, account_name: Option<&str>) -> Result<(Conn, String), CliError> {
    let mut sup = client::supervisor()?;
    let ws = drive::workspace(&mut sup)?;
    let p = project(&ws, name)?;
    let account = account(&mut sup, account_name)?;
    let applied = edit(
        &mut sup,
        json!({"type": "new_tab", "project": p.id.to_string(), "cwd": p.root, "owner": Owner::Server, "account": account}),
    )?;
    let pane = created(&applied)?;
    Ok((sup, pane))
}

/// `split`: as in the app, side by side unless `stacked` (`--horizontal`).
pub fn split(
    args: &PaneArgs,
    stacked: bool,
    account_name: Option<&str>,
) -> Result<(Conn, String), CliError> {
    let mut sup = client::supervisor()?;
    let pane = drive::find(&mut sup, args)?;
    let account = account(&mut sup, account_name)?;
    // The model names a split by how its panes lie: "horizontal" is side by side.
    let dir = if stacked { "vertical" } else { "horizontal" };
    let applied = edit(
        &mut sup,
        json!({"type": "split", "pane": pane.id, "dir": dir, "cwd": pane.cwd, "account": account}),
    )?;
    let new = created(&applied)?;
    Ok((sup, new))
}

pub fn break_pane(args: &PaneArgs) -> Result<(Conn, String), CliError> {
    let mut sup = client::supervisor()?;
    let pane = drive::find(&mut sup, args)?;
    edit(&mut sup, json!({"type": "break_pane", "pane": pane.id}))?;
    Ok((sup, pane.short))
}

/// `add-project` and `new-project`: the folder is on the server's machine.
/// A relative path is taken from here when the server is this machine's.
pub fn open_project(
    path: &str,
    name: Option<String>,
    create: bool,
    git: bool,
) -> Result<(Conn, String), CliError> {
    let path = if std::path::Path::new(path).is_absolute() || !client::is_local() {
        path.to_owned()
    } else {
        std::env::current_dir()?
            .join(path)
            .to_string_lossy()
            .into_owned()
    };
    let mut sup = client::supervisor()?;
    match request(
        &mut sup,
        Msg::OpenProject {
            path,
            name,
            create,
            git,
        },
    )? {
        Msg::Opened { pane, .. } => Ok((sup, panes::short(&pane).to_owned())),
        other => Err(unexpected(&other)),
    }
}

/// Refuses, in the app's words (`BusyPaneGate.refusal`), when any of
/// `panes` (full ids) runs a program and nothing was forced.
pub fn gate(sup: &mut Conn, panes: Vec<String>, force: bool) -> Result<(), CliError> {
    if force || panes.is_empty() {
        return Ok(());
    }
    let busy = match request(sup, Msg::Busy { panes })? {
        Msg::BusyPanes { busy } => busy,
        other => return Err(unexpected(&other)),
    };
    if busy.is_empty() {
        return Ok(());
    }
    let one = busy.len() == 1;
    let list: Vec<String> = busy
        .iter()
        .map(|b| {
            format!(
                "{} ({})",
                b["pane"].as_str().unwrap_or("?"),
                b["command"].as_str().unwrap_or("?")
            )
        })
        .collect();
    Err(CliError::new(
        EXIT_ERROR,
        format!(
            "{} busy {}: {} — pass --force to close {} anyway",
            busy.len(),
            if one { "pane" } else { "panes" },
            list.join(", "),
            if one { "it" } else { "them" }
        ),
    ))
}

/// `close`: the pane, or with `tab` its whole tab.
pub fn close(args: &PaneArgs, tab: bool, force: bool) -> Result<(), CliError> {
    let mut sup = client::supervisor()?;
    let ws = drive::workspace(&mut sup)?;
    let here = client::is_local()
        .then(|| std::env::var("ZETTY_PANE").ok())
        .flatten();
    let pane = panes::resolve(
        &ws,
        args.pane.as_deref(),
        args.cwd.as_deref(),
        here.as_deref(),
    )?;
    let ending: Vec<String> = if tab {
        ws.panes()
            .filter(|(_, t, _)| t.id.to_string() == pane.tab_id)
            .map(|(_, _, p)| p.id.to_string())
            .collect()
    } else {
        vec![pane.id.clone()]
    };
    gate(&mut sup, ending, force)?;
    let e = if tab {
        json!({"type": "close_tab", "tab": pane.tab_id})
    } else {
        json!({"type": "close_pane", "pane": pane.id})
    };
    edit(&mut sup, e)?;
    Ok(())
}

/// `remove-project`: the project and every session in it.
pub fn remove_project(name: &str, force: bool, fetch: bool, discard: bool) -> Result<(), CliError> {
    let mut sup = client::supervisor()?;
    let ws = drive::workspace(&mut sup)?;
    let p = project(&ws, Some(name))?;
    if p.clone_source.is_none() && (fetch || discard) {
        return Err(CliError::new(
            EXIT_ERROR,
            format!(
                "--fetch and --discard are only for clones, and {} is not one",
                p.name
            ),
        ));
    }
    let ending = ws
        .panes()
        .filter(|(q, _, _)| q.id == p.id)
        .map(|(_, _, pane)| pane.id.to_string())
        .collect();
    gate(&mut sup, ending, force)?;
    if p.clone_source.is_some() {
        return crate::clones::remove(&mut sup, p, fetch, discard);
    }
    edit(
        &mut sup,
        json!({"type": "remove_project", "project": p.id.to_string()}),
    )?;
    Ok(())
}
