//! zettyd: Zetty's session supervisor. It starts each session in its own
//! holder process, finds them again after its own restart, and answers
//! clients that want a list, a new session or a holder's socket.

pub mod accounts;
pub mod adopt;
pub mod agents;
pub mod api;
pub mod app_link;
pub mod busy;
pub mod checkpoint;
pub mod claude_hooks;
/// The blocking client, which the app's library shares from zetty-proto.
pub use zetty_proto::client;
pub mod auto_hibernate;
pub mod clone;
pub mod dirs;
pub mod durable;
pub mod hibernate;
pub mod holder_pane;
pub mod incoming;
pub mod links;
#[cfg(debug_assertions)]
pub mod loopback;
pub mod moves;
#[cfg(feature = "tailnet")]
pub mod node_state;
pub mod owners;
pub mod pane_handoff;
pub mod permissions;
pub mod pipe;
pub mod project_settings;
pub mod projects;
pub mod reap;
pub mod recovery;
pub mod registry;
pub mod relay;
pub mod scratch;
pub mod service;
pub mod serving;
pub mod sessions;
pub mod settings;
pub mod setup;
pub mod spawn;
pub mod state;
pub mod status;
pub mod switch;
#[cfg(feature = "tailnet")]
pub mod tailnet;
pub mod transport;
pub mod update;
pub mod wake;
pub mod workspace;
