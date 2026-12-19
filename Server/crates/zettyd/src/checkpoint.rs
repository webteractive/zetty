//! Screen checkpoints: every pane's screen and scrollback, saved now and
//! then so that after a reboot the rebuilt pane shows what it showed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use zetty_proto::Msg;

use crate::api::State;
use crate::durable;
use crate::registry::holder_call;

/// The first round, a minute after start, then every five (the app's
/// recovery checkpoint timings). `ZETTY_CHECKPOINT_SECS` sets both.
pub const FIRST: Duration = Duration::from_secs(60);
pub const EVERY: Duration = Duration::from_secs(300);
const HOLDER_TIMEOUT: Duration = Duration::from_secs(10);

pub fn snapshot_path(snapshots: &Path, session: &str) -> PathBuf {
    snapshots.join(format!("{session}.vt"))
}

pub fn intervals() -> (Duration, Duration) {
    match std::env::var("ZETTY_CHECKPOINT_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        Some(secs) if secs > 0 => (Duration::from_secs(secs), Duration::from_secs(secs)),
        _ => (FIRST, EVERY),
    }
}

pub async fn run(state: Arc<State>, snapshots: PathBuf) {
    let (first, every) = intervals();
    tokio::time::sleep(first).await;
    loop {
        round(&state, &snapshots).await;
        tokio::time::sleep(every).await;
    }
}

/// One pass: each awake pane with a running session, one at a time, each
/// snapshot a holder wrote flushed to the disk; then snapshots of panes no
/// longer in the workspace are removed, unless the workspace itself was set
/// aside as unreadable (its screens are kept for a restore by hand).
pub async fn round(state: &Arc<State>, snapshots: &Path) {
    // Rounds run one at a time, so a temp file left now is from a write
    // that died midway.
    let _ = durable::sweep_temps(snapshots, Duration::ZERO);
    let ws = state.workspace.workspace();
    let mut known = HashSet::new();
    for (project, _, pane) in ws.panes() {
        known.insert(pane.session.clone());
        if project.hibernated
            || pane.elsewhere.is_some()
            || state.registry.get(&pane.session).is_none()
        {
            continue;
        }
        let path = snapshot_path(snapshots, &pane.session);
        let (holders, name) = (state.registry.holders().to_path_buf(), pane.session.clone());
        let _ = tokio::task::spawn_blocking(move || {
            let msg = Msg::Checkpoint {
                path: path.display().to_string(),
            };
            if let Ok(Msg::Checkpointed { written: true }) =
                holder_call(&holders, &name, msg, HOLDER_TIMEOUT)
            {
                let _ = durable::sync_written(&path);
            }
        })
        .await;
    }
    if state.workspace.was_set_aside() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(snapshots) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(session) = name.strip_suffix(".vt")
            && !known.contains(session)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
