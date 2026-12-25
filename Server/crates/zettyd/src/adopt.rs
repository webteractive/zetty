//! Adopting this machine's app's Tailscale sign-in, once: one Zetty device
//! per machine, held by the server. The device the server had is signed
//! out, the app's sign-in is saved as the server's, the device is named,
//! and the server exits for its service manager (launchd's `KeepAlive`,
//! systemd's `Restart=always`) to start it on the adopted sign-in. The
//! sign-in only ever comes in: nothing answers with it.

use std::sync::Arc;
use std::time::Duration;

use zetty_model::peers;
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;
use crate::transport;

/// How long after `Adopted` the server exits: time for the answer to go
/// out before the connection ends with the process.
pub const EXIT_AFTER: Duration = Duration::from_millis(300);

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

/// `hex` as bytes; None for an odd length or a non-hex digit.
pub fn from_hex(hex: &str) -> Option<Vec<u8>> {
    let hex = hex.as_bytes();
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    hex.chunks(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect()
}

/// Saves `blob` as this server's sign-in under `name`, then signs out the
/// device it had. `Ok` means the caller answers `Adopted` and the server
/// exits; an error leaves everything running as it was.
pub async fn adopt(state: &Arc<State>, hex: &str, name: &str) -> Result<(), Msg> {
    let name = name.trim();
    if !peers::is_zetty(name) {
        return Err(error(
            ErrorCode::BadName,
            format!("{name:?} is not a Zetty device name (zetty-…)"),
        ));
    }
    let blob = from_hex(hex)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| error(ErrorCode::Usage, "the sign-in to adopt is empty or not hex"))?;
    // The old node's own saves stop first (waiting for one under way), so
    // nothing it persists later lands over the adopted sign-in. Then the
    // adopted one is saved; only once it is does the old device go.
    tokio::task::spawn_blocking(transport::stop_saves)
        .await
        .map_err(|e| error(ErrorCode::Internal, e.to_string()))?;
    let root = state.state_root.clone();
    let owned = name.to_owned();
    let saved = tokio::task::spawn_blocking(move || {
        transport::save_state(&root, &blob)?;
        transport::save_name(&root, &owned)
    })
    .await;
    let failed = match saved {
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some(format!("could not save the sign-in: {e}")),
        Err(e) => Some(e.to_string()),
    };
    if let Some(why) = failed {
        // Nothing was given up: the old device stays, saving as before.
        transport::resume_saves();
        return Err(error(ErrorCode::Internal, why));
    }
    // The old device is signed out. Its keys are kept nowhere now (the
    // Keychain item holds the adopted sign-in; Linux's backup copy is
    // deleted), so a sign-out that fails (offline) leaves a device nothing
    // can use; the log says to remove it.
    if let Some(node) = crate::api::settled_node(state).await {
        match tokio::task::spawn_blocking(move || node.logout()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => eprintln!(
                "zettyd: the old Tailscale device was not signed out ({e}); \
                 remove it in the tailnet's admin console"
            ),
            Err(e) => eprintln!("zettyd: signing out the old Tailscale device failed: {e}"),
        }
    }
    let root = state.state_root.clone();
    if let Ok(Err(e)) =
        tokio::task::spawn_blocking(move || transport::drop_state_backup(&root)).await
    {
        eprintln!("zettyd: could not delete the old sign-in's backup: {e}");
    }
    Ok(())
}

/// Exits the server once `Adopted` has had time to go out.
pub fn exit_soon() {
    std::thread::spawn(|| {
        std::thread::sleep(EXIT_AFTER);
        std::process::exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::from_hex;

    #[test]
    fn hex_reads_both_cases_and_refuses_the_rest() {
        assert_eq!(from_hex("00ff0A"), Some(vec![0, 255, 10]));
        assert_eq!(from_hex(""), Some(vec![]));
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
    }
}
