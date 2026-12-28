//! Scratch panes: throwaway terminals, each its own project, gone with
//! their pane.

use std::time::Duration;

/// How long a scratch pane nobody owns may sit with no view attached and
/// its shell in front before it is ended.
pub const IDLE_DETACHED: Duration = Duration::from_secs(30 * 60);

/// The first of "scratch", "scratch 2", "scratch 3"… that no scratch
/// project has (the app's `WorkspaceModel.nextScratchName`).
pub fn next_name(existing: &[String]) -> String {
    let taken = |n: &str| existing.iter().any(|e| e == n);
    if !taken("scratch") {
        return "scratch".to_owned();
    }
    (2..)
        .map(|n| format!("scratch {n}"))
        .find(|n| !taken(n))
        .unwrap_or_default()
}
