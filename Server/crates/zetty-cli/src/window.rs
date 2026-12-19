//! Verbs only the Zetty app can carry out (it owns the window), `attach`
//! by pane, and `remote sign-in`.

use serde_json::json;
use zetty_proto::Msg;

use crate::client::{self, CliError, EXIT_ERROR, request, unexpected};
use crate::drive::{self, PaneArgs};

/// Sends a window verb, with its arguments as typed, to the app attached
/// to the server; the app parses them. Until one attaches (phase 7) the
/// server says so.
pub fn app(verb: &str, argv: &[String]) -> Result<(), CliError> {
    let mut sup = client::supervisor()?;
    let req = Msg::AppRequest {
        verb: verb.into(),
        args: json!({ "argv": argv }),
    };
    match request(&mut sup, req)? {
        Msg::AppDone { output } => {
            print!("{}", crate::output::printable_text(&output));
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// `attach`: the session of the pane `args` names.
pub fn attach(args: &PaneArgs) -> Result<u8, CliError> {
    let mut sup = client::supervisor()?;
    let pane = drive::find(&mut sup, args)?;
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
