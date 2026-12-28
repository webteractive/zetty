//! `hibernate`, `wake`, `restart-agent`, `accounts` and `run`.

use std::os::unix::process::CommandExt;

use serde_json::json;
use zetty_model::agents::Harness;
use zetty_proto::Msg;

use crate::client::{self, CliError, EXIT_ERROR, EXIT_USAGE, request, unexpected};
use crate::drive::{self, PaneArgs};
use crate::layout;
use crate::output::printable;

/// What `hibernate` asked of the server.
pub struct HibernateArgs<'a> {
    pub force: bool,
    pub no_handoff: bool,
    /// The pane asking (a prefix of its id): not gated, never typed into.
    pub asking: Option<&'a str>,
    pub cancel: bool,
}

/// Starts a hibernate; the agents compact first, so the project is put away
/// later, unless none has anything to hand off. Prints what it started:
/// for `--self`, only `compact` or `none`, the asking pane's next step.
/// Whether any of these panes is writing its handoff (a hibernate of their
/// project in progress), from the server's status.
fn handing_off(sup: &mut zettyd::client::Conn, panes: &[&zetty_model::Pane]) -> bool {
    let Ok(Msg::Status { status }) = sup.request(Msg::GetStatus) else {
        return false;
    };
    let writing: Vec<&str> = status["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|p| p["tabs"].as_array().into_iter().flatten())
        .flat_map(|t| t["panes"].as_array().into_iter().flatten())
        .filter(|q| q["handoff"] == "writing")
        .filter_map(|q| q["id"].as_str())
        .collect();
    panes.iter().any(|q| {
        let id = q.id.to_string();
        writing.iter().any(|w| !w.is_empty() && id.starts_with(w))
    })
}

pub fn hibernate(name: &str, args: &HibernateArgs) -> Result<String, CliError> {
    let mut sup = client::supervisor()?;
    let ws = drive::workspace(&mut sup)?;
    let p = layout::project(&ws, Some(name))?;
    if args.cancel {
        // Sent as is: `request` would make "not being hibernated" a
        // missing session.
        return match sup.request(Msg::CancelHibernate {
            project: p.id.to_string(),
        })? {
            Msg::HibernateCancelled => Ok(format!("cancelled; {} stays awake\n", p.name)),
            Msg::Error {
                code: zetty_proto::ErrorCode::NotFound,
                ..
            } => Err(CliError::new(
                EXIT_ERROR,
                format!("{} is not being hibernated", p.name),
            )),
            Msg::Error { message, .. } => Err(CliError::new(EXIT_ERROR, message)),
            other => Err(unexpected(&other)),
        };
    }
    let panes: Vec<_> = p.tabs.iter().flat_map(|t| t.root.panes()).collect();
    let own = match args.asking {
        None => None,
        Some(prefix) => {
            let found: Vec<_> = panes
                .iter()
                .filter(|q| !prefix.is_empty() && q.id.to_string().starts_with(prefix))
                .collect();
            match found.as_slice() {
                [one] => Some(one.id.to_string()),
                _ => {
                    return Err(CliError::new(
                        EXIT_ERROR,
                        format!("pane {prefix} is not one of project \"{}\"'s panes", p.name),
                    ));
                }
            }
        }
    };
    let gated = layout::gate(
        &mut sup,
        panes
            .iter()
            .map(|q| q.id.to_string())
            .filter(|q| Some(q) != own.as_ref())
            .collect(),
        args.force,
        true,
    );
    if let Err(busy) = gated {
        // Its agents are busy writing their handoffs: that is the reason,
        // and --force would not get past it.
        if handing_off(&mut sup, &panes) {
            return Err(CliError::new(
                EXIT_ERROR,
                format!(
                    "project \"{}\" is already being hibernated; its handoffs are being written",
                    p.name
                ),
            ));
        }
        return Err(busy);
    }
    let asking = own.is_some();
    let msg = Msg::Hibernate {
        project: p.id.to_string(),
        handoff: !args.no_handoff,
        own,
    };
    let (compacting, own) = match request(&mut sup, msg)? {
        Msg::Hibernating { compacting, own } => (compacting, own),
        other => return Err(unexpected(&other)),
    };
    if asking {
        return Ok(format!("{}\n", own.as_deref().unwrap_or("none")));
    }
    if compacting > 0 {
        return Ok(format!(
            "compacting {compacting} {}; the project is put away when {} finish{}\n",
            if compacting == 1 { "agent" } else { "agents" },
            if compacting == 1 { "it" } else { "they" },
            if compacting == 1 { "es" } else { "" },
        ));
    }
    Ok(String::new())
}

/// How `wake` starts the project's agents, or with `pane`, the one pane it
/// keeps.
pub struct WakeArgs<'a> {
    /// `Some("")` for a bare `--fresh`, `Some(harness)` for `--fresh=H`.
    pub fresh: Option<&'a str>,
    pub shell: bool,
    pub pane: Option<&'a str>,
    pub handoff: Option<&'a str>,
}

pub fn wake(name: &str, args: &WakeArgs) -> Result<String, CliError> {
    let mut sup = client::supervisor()?;
    let ws = drive::workspace(&mut sup)?;
    let p = layout::project(&ws, Some(name))?;
    let fresh = args.fresh.is_some();
    let req = match args.pane {
        Some(pane) => {
            let id = one_pane(p, pane)?;
            let start = match (args.handoff, args.fresh, args.shell) {
                (Some(r), None, false) => format!("handoff:{r}"),
                (None, Some(h), false) if !h.is_empty() => format!("fresh:{h}"),
                (None, Some(_), false) => {
                    return Err(CliError::new(
                        EXIT_USAGE,
                        "a pane starts fresh with a harness: --fresh=claude or --fresh=codex",
                    ));
                }
                (None, None, true) => "shell".to_owned(),
                _ => {
                    return Err(CliError::new(
                        EXIT_USAGE,
                        "--pane needs one of --handoff PANE, --fresh=HARNESS or --shell",
                    ));
                }
            };
            Msg::WakePane {
                project: p.id.to_string(),
                pane: id,
                start,
            }
        }
        None => {
            if args.handoff.is_some() || args.fresh.is_some_and(|h| !h.is_empty()) {
                return Err(CliError::new(
                    EXIT_USAGE,
                    "--handoff and --fresh=HARNESS pick how one pane starts: add --pane",
                ));
            }
            let mode = if args.shell {
                "shell"
            } else if fresh {
                "fresh"
            } else {
                "resume"
            };
            Msg::Wake {
                project: p.id.to_string(),
                mode: mode.into(),
            }
        }
    };
    match request(&mut sup, req)? {
        Msg::Woke { agents: 0 } => Ok(format!("Woke {}.", printable(&p.name))),
        Msg::Woke { agents } => Ok(format!(
            "Woke {}, {} {agents} {}.",
            printable(&p.name),
            if fresh { "starting" } else { "resuming" },
            if agents == 1 { "agent" } else { "agents" }
        )),
        other => Err(unexpected(&other)),
    }
}

/// The project's pane whose id starts with `short` (8 characters or more,
/// as `status` prints them).
fn one_pane(p: &zetty_model::Project, short: &str) -> Result<String, CliError> {
    let short = short.to_ascii_lowercase();
    let found: Vec<String> = p
        .tabs
        .iter()
        .flat_map(|t| t.root.panes())
        .map(|q| q.id.to_string())
        .filter(|id| short.len() >= 8 && id.starts_with(&short))
        .collect();
    match found.as_slice() {
        [id] => Ok(id.clone()),
        [] => Err(CliError::new(
            EXIT_ERROR,
            format!("no pane {short} in project \"{}\"", printable(&p.name)),
        )),
        _ => Err(CliError::new(
            EXIT_ERROR,
            format!("{short} names more than one pane: give more of its id"),
        )),
    }
}

pub fn restart_agent(args: &PaneArgs, force: bool) -> Result<String, CliError> {
    let mut sup = client::supervisor()?;
    let pane = drive::find(&mut sup, args)?;
    pane.reachable()?;
    match request(
        &mut sup,
        Msg::RestartAgent {
            pane: pane.id,
            force,
            // --force discards what the box holds, as the app's does.
            keep_input: !force,
        },
    )? {
        // Answered once it has started, in the app's word.
        Msg::Restarted => Ok("restarting".into()),
        other => Err(unexpected(&other)),
    }
}

/// `handoff`: hands the pane's agent work to a fresh session, through the
/// server, in the app's words: "handing off", "cancelled", or for `--self`
/// the prompt the asking agent submits itself.
pub fn handoff(
    args: &PaneArgs,
    to: Option<String>,
    asking: bool,
    force: bool,
    cancel: bool,
    brief_only: bool,
) -> Result<String, CliError> {
    let mut sup = client::supervisor()?;
    let pane = drive::find(&mut sup, args)?;
    pane.reachable()?;
    match request(
        &mut sup,
        Msg::Handoff {
            pane: pane.id,
            to,
            asking,
            force,
            cancel,
            brief_only,
        },
    )? {
        Msg::HandoffAsked { prompt } => Ok(prompt),
        Msg::HandoffStarted => Ok("handing off".into()),
        Msg::HandoffCancelled => Ok("cancelled".into()),
        other => Err(unexpected(&other)),
    }
}

fn accounts_of(sup: &mut zettyd::client::Conn) -> Result<Vec<serde_json::Value>, CliError> {
    match request(sup, Msg::GetAccounts)? {
        Msg::Accounts { accounts } => Ok(accounts.as_array().cloned().unwrap_or_default()),
        other => Err(unexpected(&other)),
    }
}

pub fn accounts(as_json: bool) -> Result<String, CliError> {
    let mut sup = client::supervisor()?;
    let list = accounts_of(&mut sup)?;
    Ok(if as_json {
        serde_json::to_string_pretty(&json!({ "accounts": list }))
            .map_err(|e| CliError::new(EXIT_ERROR, e.to_string()))?
            + "\n"
    } else {
        crate::output::account_table(&list)
    })
}

/// `permissions`: the holder identity's grants, after asking for one when
/// `kind` names it.
pub fn permissions(kind: Option<&str>, as_json: bool) -> Result<String, CliError> {
    let mut sup = client::supervisor()?;
    let ask = match kind {
        Some(kind) => Msg::RequestPermission { kind: kind.into() },
        None => Msg::GetPermissions,
    };
    let report = match request(&mut sup, ask)? {
        Msg::Permissions { report } => report,
        other => return Err(unexpected(&other)),
    };
    if as_json {
        return Ok(serde_json::to_string_pretty(&report)
            .map_err(|e| CliError::new(EXIT_ERROR, e.to_string()))?
            + "\n");
    }
    if report["supported"] == false {
        return Ok("No grants needed here (not macOS).\n".into());
    }
    let mut out = String::new();
    for g in report["grants"].as_array().into_iter().flatten() {
        let title = match g["kind"].as_str().unwrap_or("") {
            "full_disk" => "Full Disk Access",
            "accessibility" => "Accessibility",
            "screen_recording" => "Screen Recording",
            other => other,
        };
        out += &format!("{title:<18}{}\n", g["status"].as_str().unwrap_or("unknown"));
    }
    Ok(out)
}

/// `run`: becomes the account's harness, with its config directory, here.
pub fn run(name: &str, args: &[String]) -> Result<(), CliError> {
    if !client::is_local() {
        return Err(CliError::new(
            EXIT_ERROR,
            "run starts the agent on this machine: it takes this machine's server, not --server",
        ));
    }
    let mut sup = client::supervisor()?;
    let list = accounts_of(&mut sup)?;
    let Some(account) = list.iter().find(|a| {
        a["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
            || a["id"].as_str() == Some(name)
    }) else {
        let known: Vec<&str> = list.iter().filter_map(|a| a["name"].as_str()).collect();
        return Err(CliError::new(
            EXIT_ERROR,
            if known.is_empty() {
                format!("no account named {name:?}: no accounts are configured")
            } else {
                format!(
                    "no account named {name:?}: known accounts: {}",
                    known.join(", ")
                )
            },
        ));
    };
    let harness = Harness::from(account["harness"].as_str().unwrap_or("").to_owned());
    let (Some(var), Some(dir)) = (harness.config_var(), account["config_dir"].as_str()) else {
        return Err(CliError::new(
            EXIT_ERROR,
            format!("{name} is not an account zetty-rs can run"),
        ));
    };
    let program = String::from(harness);
    let e = std::process::Command::new(&program)
        .args(args)
        .env(var, dir)
        .exec();
    Err(CliError::new(
        EXIT_ERROR,
        format!("could not run {program}: {e}"),
    ))
}
