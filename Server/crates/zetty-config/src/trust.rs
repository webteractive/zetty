//! The repo startup commands the user agreed to run (`StartupCommandTrust`).
//! A repo's `.zetty/project.json` types its commands into the user's
//! shells, so Zetty asks before the first run and again whenever they
//! change: an approval is a fingerprint of exactly what was shown.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::layout::TemplateCommand;
use crate::sha256::sha256_hex;

/// SHA-256 over each folder and command, length-prefixed so no two
/// different lists run together into the same bytes. Must match what the
/// app recorded, or every approval on disk asks again.
pub fn fingerprint(commands: &[TemplateCommand]) -> String {
    let mut bytes = Vec::new();
    for entry in commands {
        for field in [&entry.working_dir, &entry.command] {
            bytes.extend_from_slice(format!("{}:", field.len()).as_bytes());
            bytes.extend_from_slice(field.as_bytes());
        }
    }
    sha256_hex(&bytes)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupCommandTrust {
    /// Canonical project root → fingerprint of the commands approved there.
    pub approved: BTreeMap<String, String>,
}

impl StartupCommandTrust {
    /// No commands need no approval.
    pub fn allows(&self, commands: &[TemplateCommand], key: &str) -> bool {
        commands.is_empty()
            || self
                .approved
                .get(key)
                .is_some_and(|f| *f == fingerprint(commands))
    }

    pub fn approve(&mut self, commands: &[TemplateCommand], key: &str) {
        self.approved.insert(key.to_owned(), fingerprint(commands));
    }
}
