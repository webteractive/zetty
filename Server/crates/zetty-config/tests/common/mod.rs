//! What the app's `SettingContext.test` knows, for the Rust side.
#![allow(dead_code)]

use zetty_config::descriptors::{Account, Context};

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
        agent_ids: None,
        icon_exists: None,
    }
}

pub fn fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}
