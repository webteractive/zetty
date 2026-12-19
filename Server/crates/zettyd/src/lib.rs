//! zettyd: Zetty's session supervisor. It starts each session in its own
//! holder process, finds them again after its own restart, and answers
//! clients that want a list, a new session or a holder's socket.

pub mod accounts;
pub mod agents;
pub mod api;
pub mod checkpoint;
pub mod client;
pub mod dirs;
pub mod durable;
#[cfg(debug_assertions)]
pub mod loopback;
pub mod owners;
pub mod pipe;
pub mod recovery;
pub mod registry;
pub mod relay;
pub mod sessions;
pub mod spawn;
pub mod state;
pub mod transport;
pub mod workspace;
