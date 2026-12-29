//! `zetty config` for the app's settings (`AppConfigEditor`): Zetty keys
//! through the descriptors, key-layer lines, and Ghostty lines written
//! `ghostty.<key>`. Pure: `plan` returns the new config, its message, and
//! what only the app can check (C6): the app runs `checks`, then commits.

use serde::{Deserialize, Serialize};

use crate::app_config::{AppConfig, GhosttyDirective, KeyLine, is_reserved_but_unsupported};
use crate::descriptors::{
    Context, Descriptor, app_descriptor, app_descriptors, binding_values, check, is_project_key,
    setting_bindings,
};
use crate::report::{Action, ConfigCommand, ConfigReport, Entry};
use crate::text::{lines, swift_trim};
use crate::value::{SettingApplies, SettingKind, SettingRefusal, SettingValue};

pub const GHOSTTY_PREFIX: &str = "ghostty.";

/// What the app must check before the change is committed: the Ghostty
/// directives (libghostty) and the key-layer lines (its key layer).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Checks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ghostty: Option<Vec<GhosttyDirective>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_lines: Option<Vec<KeyLine>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Planned {
    pub config: AppConfig,
    pub message: String,
    pub checks: Checks,
}

fn entry<M>(d: &Descriptor<M>, model: &M) -> Entry {
    let value = (d.read)(model);
    Entry {
        key: d.key.into(),
        effective: value.clone(),
        default: d.default.clone(),
        is_default: value == d.default,
        kind: d.kind.name().into(),
        choices: d.kind.choices().map(<[String]>::to_vec),
        group: d.group.into(),
        applies: d.applies,
        value,
    }
}

/// `list` (all, or only what is off its default) or `get <key>`.
pub fn report(
    config: &AppConfig,
    all: bool,
    key: Option<&str>,
) -> Result<ConfigReport, SettingRefusal> {
    let settings = match key {
        Some(raw) => {
            let key = swift_trim(raw);
            if key.to_lowercase().starts_with(GHOSTTY_PREFIX) {
                vec![ghostty_entry(config, &key[GHOSTTY_PREFIX.len()..])]
            } else {
                vec![entry(descriptor(&key.to_lowercase())?, config)]
            }
        }
        None => {
            let names = ghostty_keys(config);
            let entries = app_descriptors()
                .iter()
                .map(|d| entry(d, config))
                .chain(names.iter().map(|k| ghostty_entry(config, k)));
            entries.filter(|e| all || !e.is_default).collect()
        }
    };
    Ok(ConfigReport {
        scope: "app".into(),
        project: None,
        settings,
        message: None,
    })
}

/// `set` or `unset` worked out, not saved.
pub fn plan(
    command: &ConfigCommand,
    config: &AppConfig,
    context: &Context,
) -> Result<Planned, SettingRefusal> {
    let raw_key = command.key.as_deref().map(swift_trim).unwrap_or("");
    if raw_key.is_empty() {
        return Err(SettingRefusal(format!(
            "which setting? zetty config {} <key>",
            command.action.word()
        )));
    }
    let key = raw_key.to_lowercase();
    if let Some(value) = &command.value {
        check::one_line(&key, value)?;
    }
    if command.action == Action::Unset
        && is_reserved_but_unsupported(&key)
        && app_descriptor(&key).is_none()
    {
        if !config.unsupported_keys.contains(&key) {
            return Err(SettingRefusal(format!("{key} is not set")));
        }
        let mut next = config.clone();
        next.unsupported_keys.retain(|k| *k != key);
        return Ok(planned(next, format!("{key} removed"), Checks::default()));
    }
    if key.starts_with(GHOSTTY_PREFIX) {
        return plan_ghostty(command, &raw_key[GHOSTTY_PREFIX.len()..], config, context);
    }
    let d = descriptor(&key)?;
    if command.add && d.kind != SettingKind::Repeatable {
        return Err(SettingRefusal(
            "--add is for bind, copy-bind and ghostty.<key>".into(),
        ));
    }
    let mut next = config.clone();
    let message = match command.action {
        Action::Set => {
            let raw = value(command, &key)?;
            if d.needs_app && !context.app {
                return Err(check::needs_app(&key));
            }
            if command.add {
                let mut values = binding_values(config, &key);
                values.push(check::text(&key, raw)?);
                next = setting_bindings(config, &key, values);
            } else {
                (d.write)(&mut next, raw, context)?;
            }
            // What the file would read back differently (0.5 seconds is
            // written "0", which is off) is refused, not saved as that.
            let saved = (d.read)(&AppConfig::parse(&next.render()));
            if saved != (d.read)(&next) {
                return Err(SettingRefusal(format!(
                    "{key}: \"{raw}\" would be saved as {}",
                    saved.display()
                )));
            }
            let shown = (d.read)(&next).display();
            if next == *config {
                format!("{key} is already {shown}")
            } else {
                format!("{key} = {shown}")
            }
        }
        Action::Unset => {
            (d.reset)(&mut next);
            if next == *config {
                format!("{key} is already the default")
            } else {
                format!("{key} = {} (the default)", (d.read)(&next).display())
            }
        }
        Action::List | Action::Get => return Err(changes_nothing(command.action)),
    };
    let checks = Checks {
        ghostty: None,
        key_lines: (next.key_lines != config.key_lines).then(|| next.key_lines.clone()),
    };
    Ok(planned(next, message, checks))
}

fn planned(config: AppConfig, message: String, checks: Checks) -> Planned {
    Planned {
        config,
        message,
        checks,
    }
}

fn changes_nothing(action: Action) -> SettingRefusal {
    SettingRefusal(format!(
        "{} changes nothing; ask for set or unset",
        action.word()
    ))
}

fn plan_ghostty(
    command: &ConfigCommand,
    name: &str,
    config: &AppConfig,
    context: &Context,
) -> Result<Planned, SettingRefusal> {
    let key = format!("{GHOSTTY_PREFIX}{name}");
    if name.is_empty() || name.chars().any(|c| c == '=' || c.is_whitespace()) {
        return Err(SettingRefusal(format!("{key}: not a Ghostty key")));
    }
    let others: Vec<GhosttyDirective> = config
        .ghostty
        .iter()
        .filter(|d| d.key != name)
        .cloned()
        .collect();
    let directives = match command.action {
        Action::Set => {
            let raw = check::text(&key, value(command, &key)?)?;
            if !context.app {
                return Err(check::needs_app(&key));
            }
            // set replaces every line of the key; --add appends one more.
            let mut kept = if command.add {
                config.ghostty.clone()
            } else {
                others
            };
            kept.push(GhosttyDirective {
                key: name.into(),
                value: raw,
            });
            kept
        }
        Action::Unset => {
            if others.len() == config.ghostty.len() {
                return Ok(planned(
                    config.clone(),
                    format!("{key} is not set"),
                    Checks::default(),
                ));
            }
            others
        }
        Action::List | Action::Get => return Err(changes_nothing(command.action)),
    };
    // Through the Settings editor's own rules: a line the parser would read
    // as a Zetty key is reported, not kept.
    let text = directives
        .iter()
        .map(|d| format!("{} = {}", d.key, d.value))
        .collect::<Vec<_>>()
        .join("\n");
    let (edited, issues) = setting_ghostty_directives(config, &text);
    if let Some(issue) = issues.first() {
        return Err(SettingRefusal(format!("{key}: {issue}")));
    }
    let mut next = config.clone();
    next.ghostty = edited.ghostty;
    let values: Vec<&str> = next
        .ghostty
        .iter()
        .filter(|d| d.key == name)
        .map(|d| d.value.as_str())
        .collect();
    let message = if next == *config {
        format!("{key} is already {}", values.join(", "))
    } else if command.action == Action::Unset {
        format!("{key} removed")
    } else {
        format!("{key} = {}", values.join(", "))
    };
    let checks = Checks {
        ghostty: (next != *config).then(|| next.ghostty.clone()),
        key_lines: None,
    };
    Ok(planned(next, message, checks))
}

/// The Settings window's Ghostty editor: every directive replaced by
/// `text`, each line read by the file parser, so exactly what it would
/// forward is kept. A line the parser would claim as a Zetty key, or one
/// that is not `key = value`, is an issue instead.
pub fn setting_ghostty_directives(config: &AppConfig, text: &str) -> (AppConfig, Vec<String>) {
    let mut directives = Vec::new();
    let mut issues = Vec::new();
    for raw in lines(text) {
        let line = swift_trim(raw);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(eq) = line
            .find('=')
            .filter(|eq| !swift_trim(&line[..*eq]).is_empty())
        else {
            issues.push(format!("expected key = value: \"{line}\""));
            continue;
        };
        if swift_trim(&line[eq + 1..]).is_empty() {
            issues.push(format!("missing a value: \"{line}\""));
            continue;
        }
        let parsed = AppConfig::parse(line).ghostty;
        if parsed.is_empty() {
            issues.push(format!(
                "{} is a Zetty setting, not a terminal one",
                swift_trim(&line[..eq])
            ));
        } else {
            directives.extend(parsed);
        }
    }
    let mut next = config.clone();
    next.ghostty = directives;
    (next, issues)
}

fn descriptor(key: &str) -> Result<&'static Descriptor<AppConfig>, SettingRefusal> {
    if let Some(d) = app_descriptor(key) {
        return Ok(d);
    }
    if is_project_key(key) {
        return Err(SettingRefusal(format!(
            "{key} is a project setting: add --project <name>"
        )));
    }
    if is_reserved_but_unsupported(key) {
        return Err(SettingRefusal(format!(
            "{key}: not a setting this Zetty has"
        )));
    }
    Err(SettingRefusal(format!(
        "{key}: not a Zetty setting (Ghostty settings are {GHOSTTY_PREFIX}{key})"
    )))
}

fn value<'a>(command: &'a ConfigCommand, key: &str) -> Result<&'a str, SettingRefusal> {
    match command.value.as_deref() {
        Some(v) if !swift_trim(v).is_empty() => Ok(v),
        _ => Err(check::needs_a_value(key)),
    }
}

/// Ghostty keys in the order they first appear.
fn ghostty_keys(config: &AppConfig) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for d in &config.ghostty {
        if !seen.contains(&d.key) {
            seen.push(d.key.clone());
        }
    }
    seen
}

fn ghostty_entry(config: &AppConfig, name: &str) -> Entry {
    let values: Vec<String> = config
        .ghostty
        .iter()
        .filter(|d| d.key == name)
        .map(|d| d.value.clone())
        .collect();
    let value = if values.is_empty() {
        SettingValue::Null
    } else {
        SettingValue::List(values.clone())
    };
    Entry {
        key: format!("{GHOSTTY_PREFIX}{name}"),
        value: value.clone(),
        effective: value,
        default: SettingValue::Null,
        is_default: values.is_empty(),
        kind: SettingKind::Repeatable.name().into(),
        choices: None,
        group: "Ghostty".into(),
        applies: SettingApplies::Now,
    }
}
