//! What each setting accepts, how it is read from its model and written
//! there, for `zetty config` (the app's `SettingDescriptor` and
//! `AppSettingKeys`). The file parser is lenient, a command is not: `set`
//! refuses what the Settings window could not have written.

use std::borrow::Cow;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::app_config::{
    AppConfig, AppearanceMode, KeyLine, SessionsViewMode, SidebarPosition, ssh_hosts_usable,
};
use crate::report::Entry;
use crate::text::{has_line_break, swift_int, swift_number, swift_trim};
use crate::value::{
    SettingApplies, SettingKind, SettingRefusal, SettingValue, parse_bool, parse_duration,
};

/// An agent account the app knows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
}

/// What only the app knows. `Context::default()` is the no-app case
/// (C6): settings only the app can check are refused then.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Context {
    /// The app is the caller and runs `Checks` before committing.
    #[serde(default)]
    pub app: bool,
    pub dark_schemes: Option<Vec<String>>,
    pub light_schemes: Option<Vec<String>>,
    pub palette: Option<Vec<String>>,
    pub accounts: Option<Vec<Account>>,
    pub agent_ids: Option<Vec<String>>,
    /// The app checked the icon being set (SF Symbols).
    pub icon_exists: Option<bool>,
}

pub type Read<M> = Box<dyn Fn(&M) -> SettingValue + Send + Sync>;
pub type Write<M> = Box<dyn Fn(&mut M, &str, &Context) -> Result<(), SettingRefusal> + Send + Sync>;
pub type Reset<M> = Box<dyn Fn(&mut M) + Send + Sync>;

/// One setting.
pub struct Descriptor<M> {
    /// Built at run time for the `env.` and `agent.` families.
    pub key: Cow<'static, str>,
    pub kind: SettingKind,
    pub group: &'static str,
    pub applies: SettingApplies,
    pub default: SettingValue,
    pub read: Read<M>,
    pub write: Write<M>,
    pub reset: Reset<M>,
    /// Only the app can check a value (C6): refused without it.
    pub needs_app: bool,
}

/// A descriptor as `descriptors.json` and the bridge show it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DescriptorInfo {
    pub key: String,
    pub kind: String,
    pub choices: Option<Vec<String>>,
    pub group: String,
    pub applies: SettingApplies,
    pub default: SettingValue,
}

impl<M> Descriptor<M> {
    /// The report line for `model`: what is stored, and what is in force
    /// (by default the same).
    pub fn entry(&self, model: &M, effective: Option<SettingValue>) -> Entry {
        let value = (self.read)(model);
        Entry {
            key: self.key.to_string(),
            effective: effective.unwrap_or_else(|| value.clone()),
            default: self.default.clone(),
            is_default: value == self.default,
            kind: self.kind.name().into(),
            choices: self.kind.choices().map(<[String]>::to_vec),
            group: self.group.into(),
            applies: self.applies,
            value,
        }
    }

    pub fn info(&self) -> DescriptorInfo {
        DescriptorInfo {
            key: self.key.to_string(),
            kind: self.kind.name().into(),
            choices: self.kind.choices().map(<[String]>::to_vec),
            group: self.group.into(),
            applies: self.applies,
            default: self.default.clone(),
        }
    }
}

/// The value checks `zetty config` applies, with the app's refusal texts.
pub mod check {
    use super::*;

    pub fn bool(key: &str, raw: &str) -> Result<bool, SettingRefusal> {
        parse_bool(raw).ok_or_else(|| {
            SettingRefusal(format!(
                "{key}: \"{raw}\" is not true or false (also on/off, yes/no, 1/0)"
            ))
        })
    }

    /// The choice as listed (case ignored on input).
    pub fn choice(key: &str, raw: &str, choices: &[String]) -> Result<String, SettingRefusal> {
        let wanted = swift_trim(raw).to_lowercase();
        choices
            .iter()
            .find(|c| c.to_lowercase() == wanted)
            .cloned()
            .ok_or_else(|| {
                SettingRefusal(format!(
                    "{key}: \"{raw}\" is not one of {}",
                    choices.join(", ")
                ))
            })
    }

    /// The scheme's own name from the axis `key` sets.
    pub fn scheme(key: &str, raw: &str, names: &[String]) -> Result<String, SettingRefusal> {
        let wanted = swift_trim(raw).to_lowercase();
        names
            .iter()
            .find(|n| n.to_lowercase() == wanted)
            .cloned()
            .ok_or_else(|| {
                SettingRefusal(format!(
                    "{key}: no such scheme \"{raw}\" ({})",
                    names.join(", ")
                ))
            })
    }

    pub fn duration(key: &str, raw: &str) -> Result<f64, SettingRefusal> {
        parse_duration(raw).ok_or_else(|| {
            SettingRefusal(format!(
                "{key}: \"{raw}\" is not a duration (off, 90, 90s, 15m or 2h)"
            ))
        })
    }

    pub fn positive(key: &str, raw: &str) -> Result<f64, SettingRefusal> {
        swift_number(swift_trim(raw))
            .filter(|v| *v > 0.0)
            .ok_or_else(|| SettingRefusal(format!("{key}: \"{raw}\" is not a number above 0")))
    }

    pub fn whole(key: &str, raw: &str) -> Result<i64, SettingRefusal> {
        swift_int(swift_trim(raw))
            .filter(|v| *v > 0)
            .ok_or_else(|| {
                SettingRefusal(format!("{key}: \"{raw}\" is not a whole number above 0"))
            })
    }

    pub fn text(key: &str, raw: &str) -> Result<String, SettingRefusal> {
        let value = swift_trim(raw);
        if value.is_empty() {
            return Err(needs_a_value(key));
        }
        one_line(key, value)?;
        Ok(value.to_owned())
    }

    pub fn needs_a_value(key: &str) -> SettingRefusal {
        SettingRefusal(format!(
            "{key}: needs a value (zetty config unset {key} for the default)"
        ))
    }

    /// The file is one setting per line: a second line would be read as a
    /// key of its own.
    pub fn one_line(key: &str, raw: &str) -> Result<(), SettingRefusal> {
        if has_line_break(raw) {
            return Err(SettingRefusal(format!("{key}: a value is one line")));
        }
        Ok(())
    }

    pub fn items(raw: &str) -> Vec<String> {
        raw.split(',')
            .map(swift_trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    }

    pub fn needs_app(key: &str) -> SettingRefusal {
        SettingRefusal(format!("{key} needs the Zetty app to check it"))
    }
}

/// The project settings' keys (`ProjectSettingKeys`), so an app-scope
/// command can say which scope a key belongs to.
pub const PROJECT_KEYS: &[&str] = &[
    "name",
    "color",
    "icon",
    "appearance",
    "theme-dark",
    "theme-light",
    "preserve-sessions",
    "notifications",
    "auto-hibernate",
    "account",
    "prompt-agent",
    "broadcast",
    "layout",
    "server-panes",
    "server-project",
];

/// `env.<NAME>` and `agent.<id>`.
pub fn is_project_family_key(key: &str) -> bool {
    let lowered = key.to_lowercase();
    lowered.starts_with("env.") || lowered.starts_with("agent.")
}

pub fn is_project_key(key: &str) -> bool {
    PROJECT_KEYS.contains(&key.to_lowercase().as_str()) || is_project_family_key(key)
}

// MARK: Key lines (the key layer itself stays Swift, C5)

/// The values of one binding key's lines, in file order.
pub fn binding_values(config: &AppConfig, key: &str) -> Vec<String> {
    config
        .key_lines
        .iter()
        .filter(|l| l.key == key)
        .map(|l| l.value.clone())
        .collect()
}

/// The key layer rebuilt the way the app's bindings editor rebuilds it: the
/// prefix (blank: the default) first, then the binding lines.
pub fn rebind(config: &AppConfig, prefix: &str, lines: Vec<KeyLine>) -> AppConfig {
    let mut next = config.clone();
    let prefix = swift_trim(prefix);
    next.key_lines = Vec::new();
    if !prefix.is_empty() {
        next.key_lines.push(KeyLine {
            key: "prefix".into(),
            value: prefix.into(),
        });
    }
    next.key_lines.extend(lines);
    next
}

/// `key`'s lines replaced by `values`, after the other binding lines.
pub fn setting_bindings(config: &AppConfig, key: &str, values: Vec<String>) -> AppConfig {
    let lines = config
        .key_lines
        .iter()
        .filter(|l| l.key != "prefix" && l.key != key)
        .cloned()
        .chain(values.into_iter().map(|value| KeyLine {
            key: key.into(),
            value,
        }))
        .collect();
    rebind(config, config.prefix_value().unwrap_or(""), lines)
}

fn binding_lines(config: &AppConfig) -> Vec<KeyLine> {
    config
        .key_lines
        .iter()
        .filter(|l| l.key != "prefix")
        .cloned()
        .collect()
}

// MARK: The app's settings

type D = Descriptor<AppConfig>;

fn defaults() -> AppConfig {
    AppConfig::default()
}

fn bool_key(
    key: &'static str,
    group: &'static str,
    applies: SettingApplies,
    get: fn(&AppConfig) -> bool,
    set: fn(&mut AppConfig, bool),
) -> D {
    D {
        key: key.into(),
        kind: SettingKind::Bool,
        group,
        applies,
        default: SettingValue::Bool(get(&defaults())),
        read: Box::new(move |c| SettingValue::Bool(get(c))),
        write: Box::new(move |c, raw, _| {
            set(c, check::bool(key, raw)?);
            Ok(())
        }),
        reset: Box::new(move |c| set(c, get(&defaults()))),
        needs_app: false,
    }
}

fn flag(
    key: &'static str,
    group: &'static str,
    get: fn(&AppConfig) -> bool,
    set: fn(&mut AppConfig, bool),
) -> D {
    bool_key(key, group, SettingApplies::Now, get, set)
}

fn choice_key(
    key: &'static str,
    group: &'static str,
    choices: &[&str],
    get: fn(&AppConfig) -> &'static str,
    set: fn(&mut AppConfig, &str),
) -> D {
    let choices: Vec<String> = choices.iter().map(|c| (*c).to_owned()).collect();
    let listed = choices.clone();
    D {
        key: key.into(),
        kind: SettingKind::Choice(choices),
        group,
        applies: SettingApplies::Now,
        default: SettingValue::String(get(&defaults()).into()),
        read: Box::new(move |c| SettingValue::String(get(c).into())),
        write: Box::new(move |c, raw, _| {
            set(c, &check::choice(key, raw, &listed)?);
            Ok(())
        }),
        reset: Box::new(move |c| set(c, get(&defaults()))),
        needs_app: false,
    }
}

fn scheme_key(
    key: &'static str,
    get: fn(&AppConfig) -> &str,
    set: fn(&mut AppConfig, String),
) -> D {
    D {
        key: key.into(),
        kind: SettingKind::Scheme,
        group: "General",
        applies: SettingApplies::Now,
        default: SettingValue::String(get(&defaults()).into()),
        read: Box::new(move |c| SettingValue::String(get(c).into())),
        write: Box::new(move |c, raw, context| {
            let names = if key == "theme-light" {
                &context.light_schemes
            } else {
                &context.dark_schemes
            };
            let names = names.as_ref().ok_or_else(|| check::needs_app(key))?;
            set(c, check::scheme(key, raw, names)?);
            Ok(())
        }),
        reset: Box::new(move |c| {
            let d = defaults();
            set(c, get(&d).to_owned())
        }),
        needs_app: true,
    }
}

fn duration_key(key: &'static str, get: fn(&AppConfig) -> f64, set: fn(&mut AppConfig, f64)) -> D {
    D {
        key: key.into(),
        kind: SettingKind::Duration,
        group: "Sessions",
        applies: SettingApplies::Now,
        default: SettingValue::Number(get(&defaults())),
        read: Box::new(move |c| SettingValue::Number(get(c))),
        write: Box::new(move |c, raw, _| {
            set(c, check::duration(key, raw)?);
            Ok(())
        }),
        reset: Box::new(move |c| set(c, get(&defaults()))),
        needs_app: false,
    }
}

fn optional_text(value: &Option<String>) -> SettingValue {
    value
        .clone()
        .map(SettingValue::String)
        .unwrap_or(SettingValue::Null)
}

fn highlight_value(command: &str) -> SettingValue {
    SettingValue::String(if command.is_empty() {
        "off".into()
    } else {
        command.into()
    })
}

fn bindings_key(key: &'static str) -> D {
    D {
        key: key.into(),
        kind: SettingKind::Repeatable,
        group: "Keys",
        applies: SettingApplies::Now,
        default: SettingValue::List(Vec::new()),
        read: Box::new(move |c| SettingValue::List(binding_values(c, key))),
        write: Box::new(move |c, raw, _| {
            *c = setting_bindings(c, key, vec![check::text(key, raw)?]);
            Ok(())
        }),
        reset: Box::new(move |c| *c = setting_bindings(c, key, Vec::new())),
        needs_app: true,
    }
}

fn build() -> Vec<D> {
    use SettingApplies::{NewPanes, Now};
    let appearance_words = ["system", "dark", "light"];
    let view_words = ["drawer", "window"];
    vec![
        // General
        choice_key(
            "appearance",
            "General",
            &appearance_words,
            |c| c.appearance.word(),
            |c, v| c.appearance = AppearanceMode::from_word(v).unwrap_or_default(),
        ),
        scheme_key("theme-dark", |c| &c.theme_dark, |c, v| c.theme_dark = v),
        scheme_key("theme-light", |c| &c.theme_light, |c, v| c.theme_light = v),
        D {
            key: "editor".into(),
            kind: SettingKind::Text,
            group: "General",
            applies: Now,
            default: optional_text(&defaults().editor),
            read: Box::new(|c| optional_text(&c.editor)),
            write: Box::new(|c, raw, _| {
                c.editor = Some(check::text("editor", raw)?);
                Ok(())
            }),
            reset: Box::new(|c| c.editor = defaults().editor),
            needs_app: false,
        },
        flag(
            "check-updates",
            "General",
            |c| c.check_updates,
            |c, v| c.check_updates = v,
        ),
        choice_key(
            "sidebar-position",
            "General",
            &["left", "right"],
            |c| c.sidebar_position.word(),
            |c, v| c.sidebar_position = SidebarPosition::from_word(v).unwrap_or_default(),
        ),
        D {
            key: "zetty-home-path".into(),
            kind: SettingKind::Path,
            group: "General",
            applies: Now,
            default: optional_text(&defaults().home_path),
            read: Box::new(|c| optional_text(&c.home_path)),
            write: Box::new(|c, raw, _| {
                let value = check::text("zetty-home-path", raw)?;
                let off = ["off", "none", "default", "~"].contains(&value.to_lowercase().as_str());
                c.home_path = if off { None } else { Some(value) };
                Ok(())
            }),
            reset: Box::new(|c| c.home_path = defaults().home_path),
            needs_app: false,
        },
        flag(
            "zetty-claude-mod",
            "General",
            |c| c.claude_mod,
            |c, v| c.claude_mod = v,
        ),
        flag(
            "zetty-claude-tools",
            "General",
            |c| c.claude_tools,
            |c, v| c.claude_tools = v,
        ),
        // Sessions
        bool_key(
            "preserve-sessions",
            "Sessions",
            NewPanes,
            |c| c.preserve_sessions,
            |c, v| c.preserve_sessions = v,
        ),
        flag(
            "restore-scrollback",
            "Sessions",
            |c| c.restore_scrollback,
            |c, v| c.restore_scrollback = v,
        ),
        flag(
            "zetty-restart-recovery",
            "Sessions",
            |c| c.restart_recovery,
            |c, v| c.restart_recovery = v,
        ),
        flag(
            "zetty-zmx-auto-migrate",
            "Sessions",
            |c| c.zmx_auto_migrate,
            |c, v| c.zmx_auto_migrate = v,
        ),
        flag(
            "zetty-hibernate-handoffs",
            "Sessions",
            |c| c.hibernate_handoffs,
            |c, v| c.hibernate_handoffs = v,
        ),
        flag(
            "zetty-sidebar-hibernating",
            "Sessions",
            |c| c.show_hibernating_in_sidebar,
            |c, v| c.show_hibernating_in_sidebar = v,
        ),
        duration_key(
            "hibernate-after",
            |c| c.hibernate_after,
            |c, v| c.hibernate_after = v,
        ),
        duration_key(
            "free-background-panes-after",
            |c| c.free_background_panes_after,
            |c, v| c.free_background_panes_after = v,
        ),
        choice_key(
            "zetty-sessions-view",
            "Sessions",
            &view_words,
            |c| c.sessions_view.word(),
            |c, v| c.sessions_view = SessionsViewMode::from_word(v).unwrap_or_default(),
        ),
        choice_key(
            "zetty-tile-manager-view",
            "Sessions",
            &view_words,
            |c| c.tile_manager_view.word(),
            |c, v| c.tile_manager_view = SessionsViewMode::from_word(v).unwrap_or_default(),
        ),
        flag(
            "zetty-server",
            "Sessions",
            |c| c.server_enabled,
            |c, v| c.server_enabled = v,
        ),
        D {
            key: "zetty-server-ssh-hosts".into(),
            kind: SettingKind::List,
            group: "Sessions",
            applies: Now,
            default: SettingValue::List(defaults().server_ssh_hosts),
            read: Box::new(|c| SettingValue::List(c.server_ssh_hosts.clone())),
            write: Box::new(|c, raw, _| {
                let items = check::items(raw);
                if let Some(bad) = items
                    .iter()
                    .find(|i| ssh_hosts_usable(std::slice::from_ref(*i)).is_empty())
                {
                    return Err(SettingRefusal(format!(
                        "zetty-server-ssh-hosts: \"{bad}\" is not a host ssh can be given"
                    )));
                }
                c.server_ssh_hosts = ssh_hosts_usable(&items);
                Ok(())
            }),
            reset: Box::new(|c| c.server_ssh_hosts = defaults().server_ssh_hosts),
            needs_app: false,
        },
        flag(
            "zetty-serve",
            "Sessions",
            |c| c.serve_remote,
            |c, v| c.serve_remote = v,
        ),
        flag(
            "zetty-remote-machines",
            "Sessions",
            |c| c.show_remote_machines,
            |c, v| c.show_remote_machines = v,
        ),
        // Notifications
        flag(
            "notify-sound",
            "Notifications",
            |c| c.notify_sound,
            |c, v| c.notify_sound = v,
        ),
        flag(
            "notify-badge",
            "Notifications",
            |c| c.notify_badge,
            |c, v| c.notify_badge = v,
        ),
        flag(
            "notify-system",
            "Notifications",
            |c| c.notify_system,
            |c, v| c.notify_system = v,
        ),
        // Files
        D {
            key: "viewer-highlight-command".into(),
            kind: SettingKind::Text,
            group: "Files",
            applies: Now,
            default: highlight_value(&defaults().viewer_highlight_command),
            read: Box::new(|c| highlight_value(&c.viewer_highlight_command)),
            write: Box::new(|c, raw, _| {
                let value = check::text("viewer-highlight-command", raw)?;
                let off = ["off", "none", "false"].contains(&value.to_lowercase().as_str());
                c.viewer_highlight_command = if off { String::new() } else { value };
                Ok(())
            }),
            reset: Box::new(|c| c.viewer_highlight_command = defaults().viewer_highlight_command),
            needs_app: false,
        },
        D {
            key: "viewer-max-bytes".into(),
            kind: SettingKind::PositiveNumber,
            group: "Files",
            applies: Now,
            default: SettingValue::Number(defaults().viewer_max_bytes as f64),
            read: Box::new(|c| SettingValue::Number(c.viewer_max_bytes as f64)),
            write: Box::new(|c, raw, _| {
                c.viewer_max_bytes = check::whole("viewer-max-bytes", raw)?;
                Ok(())
            }),
            reset: Box::new(|c| c.viewer_max_bytes = defaults().viewer_max_bytes),
            needs_app: false,
        },
        flag(
            "zetty-file-tree-show-hidden",
            "Files",
            |c| c.file_tree.show_hidden,
            |c, v| c.file_tree.show_hidden = v,
        ),
        flag(
            "zetty-file-tree-respect-gitignore",
            "Files",
            |c| c.file_tree.respect_gitignore,
            |c, v| c.file_tree.respect_gitignore = v,
        ),
        D {
            key: "zetty-file-tree-ignore".into(),
            kind: SettingKind::List,
            group: "Files",
            applies: Now,
            default: SettingValue::List(defaults().file_tree.extra_ignores),
            read: Box::new(|c| SettingValue::List(c.file_tree.extra_ignores.clone())),
            write: Box::new(|c, raw, _| {
                c.file_tree.extra_ignores = check::items(raw);
                Ok(())
            }),
            reset: Box::new(|c| c.file_tree.extra_ignores = defaults().file_tree.extra_ignores),
            needs_app: false,
        },
        D {
            key: "zetty-file-tree-width".into(),
            kind: SettingKind::PositiveNumber,
            group: "Files",
            applies: Now,
            default: SettingValue::Number(defaults().file_tree.width),
            read: Box::new(|c| SettingValue::Number(c.file_tree.width)),
            write: Box::new(|c, raw, _| {
                c.file_tree.width = check::positive("zetty-file-tree-width", raw)?;
                Ok(())
            }),
            reset: Box::new(|c| c.file_tree.width = defaults().file_tree.width),
            needs_app: false,
        },
        // Keys
        flag(
            "zetty-tmux-passthrough",
            "Keys",
            |c| c.tmux_passthrough,
            |c, v| c.tmux_passthrough = v,
        ),
        D {
            key: "prefix".into(),
            kind: SettingKind::Text,
            group: "Keys",
            applies: Now,
            default: SettingValue::Null,
            read: Box::new(|c| {
                c.prefix_value()
                    .map(|p| SettingValue::String(p.into()))
                    .unwrap_or(SettingValue::Null)
            }),
            write: Box::new(|c, raw, _| {
                let value = check::text("prefix", raw)?;
                *c = rebind(c, &value, binding_lines(c));
                Ok(())
            }),
            reset: Box::new(|c| *c = rebind(c, "", binding_lines(c))),
            needs_app: true,
        },
        bindings_key("bind"),
        bindings_key("copy-bind"),
    ]
}

static APP: LazyLock<Vec<D>> = LazyLock::new(build);

pub fn app_descriptors() -> &'static [Descriptor<AppConfig>] {
    &APP
}

pub fn app_descriptor(key: &str) -> Option<&'static Descriptor<AppConfig>> {
    let wanted = key.to_lowercase();
    APP.iter().find(|d| d.key == wanted)
}
