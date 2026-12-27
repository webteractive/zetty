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

/// Where the fingerprint of the last adopted sign-in is kept (0600), so
/// the same one again is known without keeping the sign-in twice.
pub const ADOPTED_FILE: &str = "tailnet-adopted";

/// What an adoption did.
#[derive(Debug, PartialEq, Eq)]
pub enum Adoption {
    /// Saved: the server exits to start on it. `old_device_left`: the
    /// device it had could not be signed out, so it stays in the tailnet,
    /// unusable, for its owner to remove.
    Done { old_device_left: bool },
    /// That very sign-in was adopted already: nothing changed. (Doing it
    /// again would sign out the device it now is.)
    Already,
}

/// A stable fingerprint of `blob` (FNV-1a, 64 bits) for telling the same
/// sign-in again; an equality check, not a secret.
pub fn fingerprint(blob: &[u8]) -> String {
    let hash = blob.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// Saves `blob` as this server's sign-in under `name`, then signs out the
/// device it had. `Done` means the caller answers `Adopted` and the server
/// exits; `Already`, it answers `Adopted` and goes on; an error leaves
/// everything running as it was.
pub async fn adopt(state: &Arc<State>, hex: &str, name: &str) -> Result<Adoption, Msg> {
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
    let print = fingerprint(&blob);
    let marker = state.state_root.join(ADOPTED_FILE);
    if std::fs::read_to_string(&marker).is_ok_and(|kept| kept.trim() == print) {
        return Ok(Adoption::Already);
    }
    // The device to sign out once the new sign-in is saved, after any
    // start under way has ended. One still starting (a Keychain prompt)
    // can't be signed out yet: nothing is taken, and the app tries again.
    // With none, a last start that failed may have left a device that
    // used the sign-in now replaced.
    let old = crate::api::settled_node(state).await;
    let start_failed = match old {
        Some(_) => false,
        None => match state.node_start.try_lock() {
            Ok(failed) => failed.is_some(),
            Err(_) => {
                return Err(error(
                    ErrorCode::Internal,
                    "its Tailscale device is still starting; try again once it has",
                ));
            }
        },
    };
    // The old node's own saves stop first (waiting for one under way), so
    // nothing it persists later lands over the adopted sign-in. Then the
    // adopted one is saved; only once it is does the old device go.
    tokio::task::spawn_blocking(transport::stop_saves)
        .await
        .map_err(|e| error(ErrorCode::Internal, e.to_string()))?;
    let root = state.state_root.clone();
    let owned = name.to_owned();
    // The name first: until the sign-in is saved, nothing is given up.
    // Once it is, the move is done: resuming the old device would leave
    // the saved sign-in and the running device apart, and a retry would
    // then sign out the adopted one. So a fingerprint that can't be kept
    // is only logged (a retry then signs the restarted device out and in
    // again, on the same sign-in).
    let saved = tokio::task::spawn_blocking(move || {
        transport::save_name(&root, &owned)?;
        transport::save_state(&root, &blob)?;
        if let Err(e) = crate::durable::write(&marker, print.as_bytes()) {
            eprintln!("zettyd: could not keep the adopted sign-in's fingerprint: {e}");
        }
        Ok::<(), std::io::Error>(())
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
    // can use: the answer says so, for its owner to remove it.
    let old_device_left = match state.transport.get().cloned().or(old) {
        None => start_failed,
        Some(node) => match tokio::task::spawn_blocking(move || node.logout()).await {
            Ok(Ok(())) => false,
            Ok(Err(e)) => {
                eprintln!("zettyd: the old Tailscale device was not signed out ({e})");
                true
            }
            Err(e) => {
                eprintln!("zettyd: signing out the old Tailscale device failed: {e}");
                true
            }
        },
    };
    let root = state.state_root.clone();
    if let Ok(Err(e)) =
        tokio::task::spawn_blocking(move || transport::drop_state_backup(&root)).await
    {
        eprintln!("zettyd: could not delete the old sign-in's backup: {e}");
    }
    Ok(Adoption::Done { old_device_left })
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
    fn the_fingerprint_is_stable() {
        // FNV-1a's published test vectors: a fingerprint must never change
        // between builds, or a retry would sign out the adopted device.
        assert_eq!(super::fingerprint(b""), "cbf29ce484222325");
        assert_eq!(super::fingerprint(b"a"), "af63dc4c8601ec8c");
    }

    #[test]
    fn hex_reads_both_cases_and_refuses_the_rest() {
        assert_eq!(from_hex("00ff0A"), Some(vec![0, 255, 10]));
        assert_eq!(from_hex(""), Some(vec![]));
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
    }
}
