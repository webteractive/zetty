//! The workspace Zetty's session server owns on its machine: projects, their
//! tabs, each tab's split tree and the panes in it. Content only: selection,
//! focus, zoom, sidebar order and the like stay in each viewing app.
//!
//! Pure: no I/O apart from drawing random ids. Edits come in as `Edit`s;
//! `Workspace::apply` changes the model and reports which pane sessions to
//! start and end.

mod id;
mod tree;
mod workspace;

pub mod accounts;
pub mod agents;
pub mod app_format;
pub mod clone;
pub mod env;
pub mod handoff;
pub mod keys;
pub mod moves;
pub mod paths;
pub mod peers;
pub mod prompt_box;
pub mod setup;
pub use id::Id;
pub use tree::{Dir, Elsewhere, Node, Owner, Pane, RATIO_MAX, RATIO_MIN};
pub use workspace::{
    Applied, Edit, EditError, MAX_PANES_PER_PROJECT, MAX_SPLIT_DEPTH, Project, Tab, Workspace,
};
