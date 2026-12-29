//! A project's private settings (`project-settings.json`) and what applies
//! to it once the app's settings fill the gaps (`ProjectSettings`,
//! `ProjectSettingsFile`, `ProjectSettingsResolver`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::app_config::AppConfig;
use crate::json::to_swift_pretty;
use crate::text::swift_trim;

/// The key Home's settings are kept under: not a path, so a project rooted
/// at the home folder never shares them.
pub const HOME_KEY: &str = "@home";

/// A spawnable agent this project turned on, and its launch command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectAgent {
    pub id: String,
    pub command: String,
}

/// One project's overrides and project-only fields. Every field is
/// optional: none follows the app's setting, or leaves the feature off.
/// Keys this build does not know are ignored, so a newer file still reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A palette id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// An SF Symbol name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// "system", "dark" or "light".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_dark_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_light_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserve_sessions_override: Option<bool>,
    /// False silences the three notify keys for this project, true forces them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications_override: Option<bool>,
    /// Kept only here, never in the repo file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    /// An agent account id; none follows the agent's own login.
    #[serde(default, rename = "accountID", skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<Vec<ProjectAgent>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_agent_on_new_pane: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_hibernate: Option<bool>,
    /// "tab", "project", "agents" or "workspace"; none is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcast_scope: Option<String>,
}

impl ProjectSettings {
    /// True when nothing is set: the file drops such entries.
    pub fn is_empty(&self) -> bool {
        *self == ProjectSettings::default()
    }
}

/// `project-settings.json`: settings by each project's canonical root path
/// (or `HOME_KEY`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettingsFile {
    #[serde(default = "schema_version")]
    pub schema_version: i64,
    #[serde(default)]
    pub settings: BTreeMap<String, ProjectSettings>,
}

fn schema_version() -> i64 {
    1
}

impl Default for ProjectSettingsFile {
    fn default() -> Self {
        ProjectSettingsFile {
            schema_version: schema_version(),
            settings: BTreeMap::new(),
        }
    }
}

impl ProjectSettingsFile {
    /// The file's text read; an unreadable file reads as empty, as the app
    /// has always taken it.
    pub fn read(text: &str) -> ProjectSettingsFile {
        serde_json::from_str(text).unwrap_or_default()
    }

    /// The file's text, as the app's JSON encoder wrote it.
    pub fn to_json(&self) -> String {
        serde_json::to_value(self)
            .map(|v| to_swift_pretty(&v))
            .unwrap_or_default()
    }

    /// `key` is already canonical (`files::canonical_key`).
    pub fn get(&self, key: &str) -> Option<&ProjectSettings> {
        self.settings.get(key)
    }

    /// Stores a project's entry, or removes it when nothing is set.
    pub fn set(&mut self, key: &str, settings: ProjectSettings) {
        if settings.is_empty() {
            self.settings.remove(key);
        } else {
            self.settings.insert(key.to_owned(), settings);
        }
    }

    /// Some project forces preserve-sessions on, so the session provider is
    /// needed even with the app's setting off.
    pub fn any_preserve_override_on(&self) -> bool {
        self.settings
            .values()
            .any(|s| s.preserve_sessions_override == Some(true))
    }
}

/// What applies to a project now: its override, else the app's setting,
/// else the built-in default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedProjectSettings {
    pub name: String,
    pub color_id: Option<String>,
    pub icon: Option<String>,
    pub appearance_override: Option<String>,
    pub theme_dark_override: Option<String>,
    pub theme_light_override: Option<String>,
    pub preserve_sessions: bool,
    pub notify_sound: bool,
    pub notify_badge: bool,
    pub notify_system: bool,
    pub env: BTreeMap<String, String>,
    pub account_id: Option<String>,
}

pub fn resolve(
    settings: Option<&ProjectSettings>,
    fallback_name: &str,
    global: &AppConfig,
) -> ResolvedProjectSettings {
    let s = settings.cloned().unwrap_or_default();
    let name = s
        .name
        .as_deref()
        .map(swift_trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(fallback_name)
        .to_owned();
    // Notifications: one override forces all three; none follows each.
    let (sound, badge, system) = match s.notifications_override {
        Some(forced) => (forced, forced, forced),
        None => (
            global.notify_sound,
            global.notify_badge,
            global.notify_system,
        ),
    };
    ResolvedProjectSettings {
        name,
        color_id: s.color,
        icon: s.icon,
        appearance_override: s.appearance_override,
        theme_dark_override: s.theme_dark_override,
        theme_light_override: s.theme_light_override,
        preserve_sessions: s
            .preserve_sessions_override
            .unwrap_or(global.preserve_sessions),
        notify_sound: sound,
        notify_badge: badge,
        notify_system: system,
        env: s.env.unwrap_or_default(),
        account_id: s.account_id,
    }
}
