//! What `zetty config` asks and answers (`ConfigCommand`, `ConfigReport`),
//! its arguments, and its human and JSON output: the Swift CLI's
//! `parseConfigInvocation` and `renderConfig`, which move here (Q2c).

use serde::{Deserialize, Serialize};

use crate::json::to_swift_pretty;
use crate::value::{SettingApplies, SettingRefusal, SettingValue};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    List,
    Get,
    Set,
    Unset,
}

impl Action {
    pub fn word(self) -> &'static str {
        match self {
            Action::List => "list",
            Action::Get => "get",
            Action::Set => "set",
            Action::Unset => "unset",
        }
    }

    fn from_word(word: &str) -> Option<Action> {
        [Action::List, Action::Get, Action::Set, Action::Unset]
            .into_iter()
            .find(|a| a.word() == word)
    }
}

/// One of list, get, set or unset, for the app's settings or (with
/// `project`) one project's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigCommand {
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// `set --add`: another line of a repeatable key.
    #[serde(default)]
    pub add: bool,
    /// `list --all`: every setting, not only those off their default.
    #[serde(default)]
    pub all: bool,
    /// A project's name or id; none for the app's settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

impl ConfigCommand {
    pub fn new(action: Action) -> ConfigCommand {
        ConfigCommand {
            action,
            key: None,
            value: None,
            add: false,
            all: false,
            project: None,
        }
    }
}

/// One setting in a report: the wire keys `zetty config --json` documents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub key: String,
    /// What is stored; for a project override, null follows the global one.
    pub value: SettingValue,
    /// What is in force.
    pub effective: SettingValue,
    /// What `unset` gives.
    pub default: SettingValue,
    pub is_default: bool,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    pub group: String,
    pub applies: SettingApplies,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRef {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigReport {
    /// "app" or "project".
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectRef>,
    pub settings: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn usage(message: impl Into<String>) -> SettingRefusal {
    SettingRefusal(message.into())
}

/// `zetty config`'s arguments as a command, and whether `--json` was
/// asked. Options come before the key; everything after it is the value,
/// flags included. The refusal is the usage error to print.
pub fn parse_args(args: &[String]) -> Result<(ConfigCommand, bool), SettingRefusal> {
    let Some(action) = args.first().and_then(|a| Action::from_word(a)) else {
        return Err(usage(
            "zetty config takes list, get, set, unset (zetty config --help)",
        ));
    };
    let first = action.word();
    let mut command = ConfigCommand::new(action);
    let mut json = false;
    let mut rest: &[String] = &args[1..];
    while let Some(next) = rest.first().filter(|n| n.starts_with("--")) {
        rest = &rest[1..];
        match next.as_str() {
            "--project" => {
                let Some(name) = rest.first() else {
                    return Err(usage("--project needs a project's name or id"));
                };
                command.project = Some(name.clone());
                rest = &rest[1..];
            }
            "--json" if !matches!(action, Action::Set | Action::Unset) => json = true,
            "--all" if action == Action::List => command.all = true,
            "--add" if action == Action::Set => command.add = true,
            _ => {
                return Err(usage(format!(
                    "zetty config {first}: unexpected option {next}"
                )));
            }
        }
    }
    match action {
        Action::List => {
            if !rest.is_empty() {
                return Err(usage(
                    "zetty config list takes no key (zetty config get <key>)",
                ));
            }
        }
        Action::Get | Action::Unset => {
            if rest.len() != 1 {
                return Err(usage(format!(
                    "zetty config {first} takes one key: zetty config {first} <key>"
                )));
            }
            command.key = Some(rest[0].clone());
        }
        Action::Set => {
            let Some(key) = rest.first() else {
                return Err(usage("zetty config set <key> <value>"));
            };
            command.key = Some(key.clone());
            if rest.len() < 2 {
                return Err(usage(format!(
                    "zetty config set {key} needs a value (zetty config unset {key} for the default)"
                )));
            }
            command.value = Some(joined_value(&rest[1..]));
        }
    }
    Ok((command, json))
}

/// The words after the key as one value: one word as it is; of several,
/// any the shell kept together around a space is single-quoted, so a
/// command line keeps it.
pub fn joined_value(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        _ => words
            .iter()
            .map(|w| shell_word(w))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// `word` as the shell needs it typed to stay one plain word: as it is
/// when every character is on the allowlist, else single-quoted.
pub fn shell_word(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.into();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The human or JSON form of a report.
pub fn render(report: &ConfigReport, json: bool, action: Action) -> String {
    if json {
        return serde_json::to_value(report)
            .map(|v| to_swift_pretty(&v))
            .unwrap_or_else(|_| "{}".into());
    }
    let project = report
        .project
        .as_ref()
        .map(|p| format!(" --project {}", shell_word(&p.name)))
        .unwrap_or_default();
    if report.settings.is_empty() {
        return format!(
            "Every setting is at its default. See them all: zetty config list{project} --all"
        );
    }
    let mut lines: Vec<String> = Vec::new();
    if let Some(p) = &report.project {
        lines.push(format!("{} ({})", p.name, p.id));
        lines.push(String::new());
    }
    let width = report
        .settings
        .iter()
        .map(|e| e.key.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    let mut groups: Vec<&str> = Vec::new();
    for entry in &report.settings {
        if !groups.contains(&entry.group.as_str()) {
            groups.push(&entry.group);
        }
    }
    for (index, group) in groups.iter().enumerate() {
        if index > 0 {
            lines.push(String::new());
        }
        lines.push((*group).to_owned());
        for entry in report.settings.iter().filter(|e| e.group == *group) {
            let mut shown = entry.value.display();
            if entry.value == SettingValue::Null && entry.effective != SettingValue::Null {
                shown = format!("follows: {}", entry.effective.display());
            }
            if entry.is_default {
                shown.push_str("  (default)");
            }
            let pad = width - entry.key.chars().count();
            lines.push(format!("  {}{}{shown}", entry.key, " ".repeat(pad)));
        }
    }
    let key = report
        .settings
        .first()
        .map(|e| e.key.as_str())
        .unwrap_or("");
    lines.push(String::new());
    lines.push(if action == Action::Get {
        format!("For agents and scripts: zetty config get{project} --json {key}")
    } else {
        format!("For agents and scripts: zetty config list{project} --json")
    });
    lines.join("\n")
}
