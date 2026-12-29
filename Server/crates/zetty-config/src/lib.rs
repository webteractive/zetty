//! Zetty's configuration and per-project settings, one implementation for
//! the app, zettyd and `zetty-rs` (design: Rust core slice 2). The Swift
//! code it replaces is the reference: `tests/fixtures` pins what Swift
//! wrote for each input, and every module is checked against it.

pub mod app_config;
pub mod app_editor;
pub mod bridge;
pub mod descriptors;
pub mod files;
pub mod json;
pub mod layout;
pub mod project;
pub mod project_editor;
pub mod report;
pub mod seams;
pub mod sha256;
pub mod text;
pub mod trust;
pub mod value;
