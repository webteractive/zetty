//! Agent accounts: a named login of a harness, kept per server (logins are
//! credentials and are never copied between machines). An account is the
//! config directory its harness reads, set through the harness's variable.

use serde::{Deserialize, Serialize};

use crate::agents::{Harness, typeable};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub harness: Harness,
    pub name: String,
    pub config_dir: String,
}

impl Account {
    /// A new account, or why it cannot be one.
    pub fn new(harness: Harness, name: &str, config_dir: &str) -> Result<Account, String> {
        if harness.config_var().is_none() {
            return Err(format!("{} has no accounts", String::from(harness)));
        }
        let name = name.trim();
        // The same rule as the lines typed into a pane, where the folder
        // ends up (`start_line`): no C0, DEL or C1 control.
        if name.is_empty() || !typeable(name) {
            return Err("an account needs a name, with no control characters".into());
        }
        if !config_dir.starts_with('/') || !typeable(config_dir) {
            return Err(
                "the config folder must be an absolute path with no control characters".into(),
            );
        }
        Ok(Account {
            id: crate::Id::random().to_string()[..12].to_owned(),
            harness,
            name: name.to_owned(),
            config_dir: config_dir.trim_end_matches('/').to_owned(),
        })
    }

    /// The variable its sessions start with.
    pub fn env(&self) -> Option<(String, String)> {
        Some((
            self.harness.config_var()?.to_owned(),
            self.config_dir.clone(),
        ))
    }
}
