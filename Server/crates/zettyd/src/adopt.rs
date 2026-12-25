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

/// Saves `blob` as this server's sign-in under `name`, having signed out
/// the device it had. `Ok` means the caller answers `Adopted` and the
/// server exits; an error leaves everything running as it was.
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
    // The device the server had goes: its own saves stop first (waiting
    // for one under way), so its signed-out state never lands over the
    // adopted sign-in; then it is signed out (best effort: it may be
    // signed out already, or never have run).
    tokio::task::spawn_blocking(transport::stop_saves)
        .await
        .map_err(|e| error(ErrorCode::Internal, e.to_string()))?;
    if let Some(node) = crate::api::settled_node(state).await {
        let _ = tokio::task::spawn_blocking(move || node.logout()).await;
    }
    let root = state.state_root.clone();
    let owned = name.to_owned();
    let saved = tokio::task::spawn_blocking(move || {
        transport::save_state(&root, &blob)?;
        transport::save_name(&root, &owned)
    })
    .await;
    match saved {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(error(
            ErrorCode::Internal,
            format!("could not save the sign-in: {e}"),
        )),
        Err(e) => Err(error(ErrorCode::Internal, e.to_string())),
    }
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
