//! The settings for the agent features zettyd runs itself
//! (`hibernate-after`, `zetty-hibernate-handoffs`, `preserve-sessions`),
//! read from the user's config file, the one the app edits
//! (`ZETTY_CONFIG_FILE`, else `$XDG_CONFIG_HOME/zetty/config`, else
//! `~/.config/zetty/config`), and watched every second. zettyd never writes
//! or makes that file: with none, every default is in force.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use zetty_config::app_config::{AppConfig, duration_text};
use zetty_config::files::{ConfigFile, ConfigService, Paths};

pub const HIBERNATE_AFTER: &str = "hibernate-after";
pub const HANDOFFS: &str = "zetty-hibernate-handoffs";
pub const PRESERVE: &str = "preserve-sessions";

/// How often the file is looked at.
const WATCH_EVERY: Duration = Duration::from_secs(1);

pub struct Settings {
    service: Arc<ConfigService>,
}

impl Settings {
    /// The file at `paths`, read now and watched from here on. One that
    /// is there but cannot be read is said once on stderr.
    pub fn open(paths: &Paths) -> Arc<Settings> {
        let file = ConfigFile {
            path: paths.config_file.clone(),
        };
        if let Err(e) = std::fs::read_to_string(&file.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "zettyd: {} not read, every default in force: {e}",
                file.path.display()
            );
        }
        let service = ConfigService::open(file, false);
        service.watch(WATCH_EVERY, Box::new(|_, _| {}));
        Arc::new(Settings { service })
    }

    fn config(&self) -> AppConfig {
        self.service.current().1
    }

    /// Whether the file is there to be read.
    pub fn from_file(&self) -> bool {
        self.service.file().path.is_file()
    }

    /// The three keys as the file writes them.
    pub fn values(&self) -> BTreeMap<String, String> {
        let c = self.config();
        BTreeMap::from([
            (HIBERNATE_AFTER.to_owned(), duration_text(c.hibernate_after)),
            (HANDOFFS.to_owned(), c.hibernate_handoffs.to_string()),
            (PRESERVE.to_owned(), c.preserve_sessions.to_string()),
        ])
    }

    /// `hibernate-after`, in seconds; 0 is off (the default).
    pub fn hibernate_after(&self) -> f64 {
        self.config().hibernate_after
    }

    /// Whether a hibernate writes handoffs: `zetty-hibernate-handoffs`,
    /// which needs `preserve-sessions` (both on by default).
    pub fn handoffs(&self) -> bool {
        let c = self.config();
        c.hibernate_handoffs && c.preserve_sessions
    }
}
