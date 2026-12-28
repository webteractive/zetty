//! Zetty's agent features, written once: zettyd runs them for server panes
//! and the app (through `zetty-client`'s `zcore_*` functions) for zmx panes.
//! Design: `docs/superpowers/specs/2026-12-29-server-run-agent-features-design.md`.

pub mod accounts;
pub mod auto_hibernate;
pub mod bridge;
pub mod busy;
pub mod compact;
pub mod foreground;
pub mod hibernate;
pub mod lines;
pub mod pane_handoff;
pub mod records;
pub mod relaunch;
pub mod restart;
pub mod scratch;
pub mod seams;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod transcripts;
pub mod wake;
