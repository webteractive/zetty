//! What the app's `SettingContext.test` knows, for the Rust side.
#![allow(dead_code)]

use zetty_config::descriptors::{Account, Context};

/// `SpawnableAgent.catalog`'s ids, in its order.
pub const AGENTS: &[&str] = &[
    "claude", "codex", "hermes", "gemini", "opencode", "pi", "cursor",
];

pub fn test_context() -> Context {
    Context {
        app: true,
        dark_schemes: Some(vec!["Zetty Dark".into()]),
        light_schemes: Some(vec!["Zetty Light".into()]),
        palette: Some(vec!["sky".into(), "rose".into()]),
        accounts: Some(vec![Account {
            id: "a1".into(),
            name: "work".into(),
        }]),
        agent_ids: Some(AGENTS.iter().map(|a| (*a).to_owned()).collect()),
        icon_exists: None,
    }
}

pub fn fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The test context with the app's answer for `icon`: only "star" exists.
pub fn context_for(value: Option<&str>) -> Context {
    Context {
        icon_exists: value.map(|v| v.trim() == "star"),
        ..test_context()
    }
}
