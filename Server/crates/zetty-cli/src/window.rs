//! Verbs only the Zetty app can carry out (it owns the window), `attach`
//! by pane, and `remote sign-in`.

use serde_json::json;
use zetty_proto::Msg;

use crate::client::{self, CliError, EXIT_ERROR, request, unexpected};
use crate::drive::{self, PaneArgs};

/// Sends a window verb, with its arguments as typed, to the app attached
/// to the server; the app parses them. With no app attached the server
/// says so.
pub fn app(verb: &str, argv: &[String]) -> Result<(), CliError> {
    let mut sup = client::supervisor()?;
    wait_for_the_app(&sup, verb)?;
    let mut args = json!({ "argv": argv });
    // Where it was asked from, so the app can read a relative path and
    // "this pane"; another machine's are no use to it.
    if client::is_local() {
        if let Ok(cwd) = std::env::current_dir() {
            args["cwd"] = json!(cwd);
        }
        // A pane the app opened on the server has only ZETTY_SURFACE.
        if let Ok(pane) = std::env::var("ZETTY_PANE").or_else(|_| std::env::var("ZETTY_SURFACE")) {
            args["pane"] = json!(pane);
        }
    }
    let req = Msg::AppRequest {
        verb: verb.into(),
        args,
    };
    match request(&mut sup, req)? {
        Msg::AppDone {
            output,
            failure,
            status,
        } => {
            out!("{}", crate::output::printable_text(&output));
            match failure {
                // Its own exit status (`move`'s 3: it may have landed).
                Some(message) => Err(CliError::new(
                    status
                        .and_then(|s| u8::try_from(s).ok())
                        .filter(|s| *s != 0)
                        .unwrap_or(EXIT_ERROR),
                    message,
                )),
                None => Ok(()),
            }
        }
        other => Err(unexpected(&other)),
    }
}

/// Waits past the server's own wait for the app, so a slow app is the
/// server's answer, never this connection's timeout.
pub fn wait_for_the_app(sup: &zettyd::client::Conn, verb: &str) -> Result<(), CliError> {
    sup.set_timeout(Some(
        zetty_proto::app_call_timeout(verb) + std::time::Duration::from_secs(5),
    ))?;
    Ok(())
}

/// `attach`: the session of the pane `args` names.
pub fn attach(args: &PaneArgs) -> Result<u8, CliError> {
    let mut sup = client::supervisor()?;
    let pane = drive::find(&mut sup, args)?;
    pane.reachable()?;
    if pane.hibernated {
        return Err(CliError::new(
            EXIT_ERROR,
            format!(
                "pane {} is hibernated: wake {} first",
                pane.short, pane.project
            ),
        ));
    }
    drop(sup);
    crate::attach::run(&pane.session)
}

/// `remote sign-in`: signs this machine's server in to Tailscale.
pub fn sign_in() -> Result<String, CliError> {
    let mut sup = client::local()?;
    match request(&mut sup, Msg::TailnetLogin)? {
        Msg::Tailnet { tailnet } => Ok(crate::output::printable(&tailnet.describe())),
        other => Err(unexpected(&other)),
    }
}
