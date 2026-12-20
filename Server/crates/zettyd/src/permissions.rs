//! The holder identity's macOS grants. Only a process judged as the holder
//! reads its status, and only the identity that asks gets a prompt, so both
//! run in a holder started for the purpose (`zetty-holder --permissions` /
//! `--request KIND`), spawned exactly as a session's holder is.

use std::ffi::OsString;
use std::path::Path;

use serde_json::Value;
use zetty_proto::{ErrorCode, Msg};

/// The kinds `zetty-holder --request` takes (`zetty_holder::grants::Grant`).
const KINDS: [&str; 3] = ["full_disk", "accessibility", "screen_recording"];

fn run(holder_exe: &Path, args: &[&str]) -> Result<Value, String> {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (_pid, line) =
        crate::spawn::spawn_disclaimed(holder_exe, &args, &[]).map_err(|e| e.to_string())?;
    let report: Value = serde_json::from_str(line.trim())
        .map_err(|e| format!("bad report from the holder: {e}"))?;
    match report.get("error").and_then(Value::as_str) {
        Some(why) => Err(why.to_owned()),
        None => Ok(report),
    }
}

fn answer(result: Result<Value, String>) -> Msg {
    match result {
        Ok(report) => Msg::Permissions { report },
        Err(message) => Msg::Error {
            code: ErrorCode::Internal,
            message,
        },
    }
}

/// `GetPermissions`. Blocks for up to the holder's ready timeout.
pub fn get(holder_exe: &Path) -> Msg {
    answer(run(holder_exe, &["--permissions"]))
}

/// `RequestPermission`: an unknown kind is refused before anything starts.
pub fn request(holder_exe: &Path, kind: &str) -> Msg {
    if !KINDS.contains(&kind) {
        return Msg::Error {
            code: ErrorCode::BadName,
            message: format!("not a grant: {kind} (full_disk, accessibility or screen_recording)"),
        };
    }
    answer(run(holder_exe, &["--request", kind]))
}
