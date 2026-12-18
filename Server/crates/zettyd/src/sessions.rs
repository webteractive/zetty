//! Starting and ending sessions: one holder process each.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use zetty_proto::{Msg, SessionInfo};

use crate::registry::{Registry, holder_call};
use crate::spawn::spawn_holder;

/// Kill waits for the program to go: SIGHUP, then SIGKILL after 3 s.
pub const KILL_TIMEOUT: Duration = Duration::from_secs(8);
pub const DEFAULT_COLS: u16 = 80;
pub const DEFAULT_ROWS: u16 = 24;

pub struct SessionSpec {
    pub name: String,
    /// Empty means `$HOME`.
    pub cwd: String,
    /// Empty means the server's `$SHELL -l`.
    pub command: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Zero means the default size; the first client to attach resizes it.
    pub cols: u16,
    pub rows: u16,
    /// A saved screen the holder shows before the program starts.
    pub replay: Option<PathBuf>,
}

pub fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/".into())
}

pub fn login_shell() -> Vec<String> {
    vec![
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()),
        "-l".into(),
    ]
}

/// Starts a holder for `spec` and registers it. The name must be valid and
/// free; a race for it is settled by the holder's bind.
pub fn start(registry: &Registry, holder_exe: &Path, spec: SessionSpec) -> io::Result<SessionInfo> {
    let cwd = if spec.cwd.is_empty() {
        home()
    } else {
        spec.cwd
    };
    let command = if spec.command.is_empty() {
        login_shell()
    } else {
        spec.command
    };
    let cols = if spec.cols == 0 {
        DEFAULT_COLS
    } else {
        spec.cols
    };
    let rows = if spec.rows == 0 {
        DEFAULT_ROWS
    } else {
        spec.rows
    };

    let mut args: Vec<OsString> = vec![
        "--dir".into(),
        registry.holders().into(),
        "--name".into(),
        spec.name.into(),
        "--cwd".into(),
        cwd.into(),
        "--cols".into(),
        cols.to_string().into(),
        "--rows".into(),
        rows.to_string().into(),
    ];
    for (k, v) in &spec.env {
        args.push("--env".into());
        args.push(format!("{k}={v}").into());
    }
    if let Some(replay) = spec.replay {
        args.push("--replay".into());
        args.push(replay.into());
    }
    args.push("--".into());
    args.extend(command.into_iter().map(OsString::from));

    let (_, info) = spawn_holder(holder_exe, &args)?;
    registry.insert(info.clone());
    Ok(info)
}

/// Ends a session and waits for it to go. A session already gone is fine.
pub fn end(registry: &Registry, name: &str) {
    if registry.get(name).is_some() {
        let _ = holder_call(registry.holders(), name, Msg::Kill, KILL_TIMEOUT);
    }
    registry.remove(name);
}
