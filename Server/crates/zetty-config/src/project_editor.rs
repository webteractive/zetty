//! `zetty config --project`: one project's settings (`ProjectSettingKeys`,
//! `ProjectConfigEditor`). Pure: the caller resolves the project, saves the
//! settings `apply` returns and carries out its action (layout capture or
//! clear, the server switches), which only the app can do.

use std::ops::Deref;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::app_config::AppConfig;
use crate::app_editor::GHOSTTY_PREFIX;
use crate::descriptors::{Context, Descriptor, app_descriptor, check};
use crate::project::{ProjectAgent, ProjectSettings};
use crate::report::{Action, ConfigCommand, ConfigReport, Entry, ProjectRef, shell_word};
use crate::text::swift_trim;
use crate::value::{SettingApplies, SettingKind, SettingRefusal, SettingValue, parse_bool};

/// One project as `zetty config --project` sees it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectConfigState {
    pub project_name: String,
    pub settings: ProjectSettings,
    /// The Project Settings sheet's Layout row: "Repo file — 2 tabs",
    /// "Global default — 1 tab" or "None".
    pub layout: String,
    /// None while zetty-server is off, or for a scratch project.
    pub server_panes: Option<bool>,
    /// None while zetty-server is off, or for Home or a scratch project.
    pub server_project: Option<bool>,
    /// The app's settings, which an override that follows falls back to.
    pub global: AppConfig,
    /// A server-project switch this project started is still running.
    #[serde(default)]
    pub server_switching: bool,
}

/// What a key does beyond saving the settings; the app carries it out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProjectAction {
    CaptureLayout,
    ClearLayout,
    ServerPanes { on: bool },
    ServerProject { on: bool },
}

/// How `list` shows an env value; `get env.<NAME>` prints it.
pub const MASKED: &str = "••••";
/// How the layout row begins when the repo file holds the layout.
pub const REPO_LAYOUT_PREFIX: &str = "Repo file";
/// Clears an override so the app's setting applies.
pub const FOLLOW: &str = "follow";

const ACTION_KEYS: [&str; 3] = ["layout", "server-panes", "server-project"];
const BROADCAST: [&str; 5] = ["off", "tab", "project", "agents", "workspace"];
const LAYOUT: [&str; 2] = ["capture", "clear"];

type D = Descriptor<ProjectConfigState>;
type Field<T> = fn(&mut ProjectSettings) -> &mut Option<T>;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn optional(value: Option<&String>) -> SettingValue {
    value.map_or(SettingValue::Null, |v| SettingValue::String(v.clone()))
}

fn follows(raw: &str) -> bool {
    swift_trim(raw).to_lowercase() == FOLLOW
}

/// A descriptor that reads an optional field and whose default is null.
fn field(
    key: &'static str,
    kind: SettingKind,
    group: &'static str,
    applies: SettingApplies,
    at: Field<String>,
    write: impl Fn(&str, &Context) -> Result<Option<String>, SettingRefusal> + Send + Sync + 'static,
    needs_app: bool,
) -> D {
    D {
        key: key.into(),
        kind,
        group,
        applies,
        default: SettingValue::Null,
        read: Box::new(move |s| optional(at(&mut s.settings.clone()).as_ref())),
        write: Box::new(move |s, raw, context| {
            *at(&mut s.settings) = write(raw, context)?;
            Ok(())
        }),
        reset: Box::new(move |s| *at(&mut s.settings) = None),
        needs_app,
    }
}

fn text(key: &'static str, at: Field<String>) -> D {
    let write = move |raw: &str, _: &Context| check::text(key, raw).map(Some);
    field(
        key,
        SettingKind::Text,
        "Identity",
        SettingApplies::Now,
        at,
        write,
        false,
    )
}

fn scheme(key: &'static str, at: Field<String>) -> D {
    let write = move |raw: &str, context: &Context| {
        if follows(raw) {
            return Ok(None);
        }
        let names = if key == "theme-light" {
            &context.light_schemes
        } else {
            &context.dark_schemes
        };
        let names = names.as_ref().ok_or_else(|| check::needs_app(key))?;
        check::scheme(key, raw, names).map(Some)
    };
    field(
        key,
        SettingKind::Scheme,
        "Appearance",
        SettingApplies::Now,
        at,
        write,
        true,
    )
}

/// true, false or follow (none).
fn tristate(key: &'static str, applies: SettingApplies, at: Field<bool>) -> D {
    D {
        key: key.into(),
        kind: SettingKind::Bool,
        group: "Sessions",
        applies,
        default: SettingValue::Null,
        read: Box::new(move |s| {
            at(&mut s.settings.clone()).map_or(SettingValue::Null, SettingValue::Bool)
        }),
        write: Box::new(move |s, raw, _| {
            let value = if follows(raw) {
                None
            } else {
                Some(parse_bool(raw).ok_or_else(|| {
                    SettingRefusal(format!("{key}: \"{raw}\" is not true, false or follow"))
                })?)
            };
            *at(&mut s.settings) = value;
            Ok(())
        }),
        reset: Box::new(move |s| *at(&mut s.settings) = None),
        needs_app: false,
    }
}

/// A key the app acts on: read here, checked, never written to the settings.
fn action_key(
    key: &'static str,
    kind: SettingKind,
    group: &'static str,
    default: SettingValue,
    read: impl Fn(&ProjectConfigState) -> SettingValue + Send + Sync + 'static,
) -> D {
    let choices = kind.choices().map(<[String]>::to_vec);
    D {
        key: key.into(),
        kind,
        group,
        applies: SettingApplies::Now,
        default,
        read: Box::new(read),
        write: Box::new(move |_, raw, _| match &choices {
            Some(choices) => check::choice(key, raw, choices).map(drop),
            None => check::bool(key, raw).map(drop),
        }),
        reset: Box::new(|_| {}),
        needs_app: true,
    }
}

fn build() -> Vec<D> {
    let appearance = strings(&["system", "dark", "light", FOLLOW]);
    let appearance_choices = appearance.clone();
    let broadcast = strings(&BROADCAST);
    let broadcast_choices = broadcast.clone();
    vec![
        // Identity
        text("name", |s| &mut s.name),
        field(
            "color",
            SettingKind::Text,
            "Identity",
            SettingApplies::Now,
            |s| &mut s.color,
            |raw, context| {
                let palette = context
                    .palette
                    .as_ref()
                    .ok_or_else(|| check::needs_app("color"))?;
                check::choice("color", raw, palette).map(Some)
            },
            true,
        ),
        field(
            "icon",
            SettingKind::Text,
            "Identity",
            SettingApplies::Now,
            |s| &mut s.icon,
            |raw, context| {
                let name = check::text("icon", raw)?;
                match context.icon_exists {
                    None => Err(check::needs_app("icon")),
                    Some(false) => Err(SettingRefusal(format!(
                        "icon: no SF Symbol named \"{name}\""
                    ))),
                    Some(true) => Ok(Some(name)),
                }
            },
            true,
        ),
        // Appearance
        field(
            "appearance",
            SettingKind::Choice(appearance),
            "Appearance",
            SettingApplies::Now,
            |s| &mut s.appearance_override,
            move |raw, _| {
                let value = check::choice("appearance", raw, &appearance_choices)?;
                Ok((value != FOLLOW).then_some(value))
            },
            false,
        ),
        scheme("theme-dark", |s| &mut s.theme_dark_override),
        scheme("theme-light", |s| &mut s.theme_light_override),
        // Sessions
        tristate("preserve-sessions", SettingApplies::NewPanes, |s| {
            &mut s.preserve_sessions_override
        }),
        tristate("notifications", SettingApplies::Now, |s| {
            &mut s.notifications_override
        }),
        tristate("auto-hibernate", SettingApplies::Now, |s| {
            &mut s.auto_hibernate
        }),
        // Agents
        field(
            "account",
            SettingKind::Text,
            "Agents",
            SettingApplies::NewPanes,
            |s| &mut s.account_id,
            |raw, context| {
                let wanted = check::text("account", raw)?;
                if wanted.to_lowercase() == FOLLOW {
                    return Ok(None);
                }
                let accounts = context
                    .accounts
                    .as_ref()
                    .ok_or_else(|| check::needs_app("account"))?;
                let lowered = wanted.to_lowercase();
                match accounts
                    .iter()
                    .find(|a| a.id == wanted || a.name.to_lowercase() == lowered)
                {
                    Some(account) => Ok(Some(account.id.clone())),
                    None => {
                        let known = accounts
                            .iter()
                            .map(|a| a.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        let listed = if known.is_empty() {
                            String::new()
                        } else {
                            format!(" (accounts: {known})")
                        };
                        Err(SettingRefusal(format!(
                            "account: no account \"{wanted}\"{listed}"
                        )))
                    }
                }
            },
            true,
        ),
        D {
            key: "prompt-agent".into(),
            kind: SettingKind::Bool,
            group: "Agents",
            applies: SettingApplies::Now,
            default: SettingValue::Bool(true),
            read: Box::new(|s| {
                SettingValue::Bool(s.settings.prompt_agent_on_new_pane.unwrap_or(true))
            }),
            write: Box::new(|s, raw, _| {
                s.settings.prompt_agent_on_new_pane =
                    (!check::bool("prompt-agent", raw)?).then_some(false);
                Ok(())
            }),
            reset: Box::new(|s| s.settings.prompt_agent_on_new_pane = None),
            needs_app: false,
        },
        D {
            key: "broadcast".into(),
            kind: SettingKind::Choice(broadcast),
            group: "Agents",
            applies: SettingApplies::Now,
            default: SettingValue::String("off".into()),
            read: Box::new(|s| {
                SettingValue::String(
                    s.settings
                        .broadcast_scope
                        .clone()
                        .unwrap_or_else(|| "off".into()),
                )
            }),
            write: Box::new(move |s, raw, _| {
                let value = check::choice("broadcast", raw, &broadcast_choices)?;
                s.settings.broadcast_scope = (value != "off").then_some(value);
                Ok(())
            }),
            reset: Box::new(|s| s.settings.broadcast_scope = None),
            needs_app: false,
        },
        // Shared and Server: actions the app carries out.
        action_key(
            "layout",
            SettingKind::Choice(strings(&LAYOUT)),
            "Shared",
            SettingValue::String("None".into()),
            |s| SettingValue::String(s.layout.clone()),
        ),
        action_key(
            "server-panes",
            SettingKind::Bool,
            "Server",
            SettingValue::Bool(false),
            |s| {
                s.server_panes
                    .map_or(SettingValue::Null, SettingValue::Bool)
            },
        ),
        action_key(
            "server-project",
            SettingKind::Bool,
            "Server",
            SettingValue::Bool(false),
            |s| {
                if s.server_switching {
                    SettingValue::String("switching".into())
                } else {
                    s.server_project
                        .map_or(SettingValue::Null, SettingValue::Bool)
                }
            },
        ),
    ]
}

static PROJECT: LazyLock<Vec<D>> = LazyLock::new(build);

pub fn project_descriptors() -> &'static [Descriptor<ProjectConfigState>] {
    &PROJECT
}

/// A fixed key's descriptor, or one built for an `env.` or `agent.` key.
enum Found {
    Fixed(&'static D),
    Built(D),
}

impl Deref for Found {
    type Target = D;
    fn deref(&self) -> &D {
        match self {
            Found::Fixed(d) => d,
            Found::Built(d) => d,
        }
    }
}

fn family<'a>(key: &'a str, prefix: &str) -> Option<&'a str> {
    key.get(..prefix.len())
        .filter(|p| p.eq_ignore_ascii_case(prefix))
        .map(|_| &key[prefix.len()..])
}

/// `agent_ids`: the agents the app can start; none takes any id (reading
/// needs no check, and setting one checks it in `write`).
fn lookup(raw_key: &str, agent_ids: Option<&[String]>) -> Option<Found> {
    let key = swift_trim(raw_key);
    if let Some(name) = family(key, "env.") {
        return env(name).map(Found::Built);
    }
    if let Some(id) = family(key, "agent.") {
        let id = id.to_lowercase();
        if agent_ids.is_some_and(|ids| !ids.contains(&id)) {
            return None;
        }
        return agent(id).map(Found::Built);
    }
    let wanted = key.to_lowercase();
    PROJECT.iter().find(|d| d.key == wanted).map(Found::Fixed)
}

fn env_name_valid(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn env(name: &str) -> Option<D> {
    if !env_name_valid(name) {
        return None;
    }
    let key = format!("env.{name}");
    let (read_name, write_name, reset_name) = (name.to_owned(), name.to_owned(), name.to_owned());
    Some(D {
        key: key.clone().into(),
        kind: SettingKind::Text,
        group: "Environment",
        applies: SettingApplies::NewPanes,
        default: SettingValue::Null,
        read: Box::new(move |s| optional(s.settings.env.as_ref().and_then(|e| e.get(&read_name)))),
        write: Box::new(move |s, raw, _| {
            check::one_line(&key, raw)?;
            s.settings
                .env
                .get_or_insert_default()
                .insert(write_name.clone(), raw.to_owned());
            Ok(())
        }),
        reset: Box::new(move |s| {
            if let Some(env) = &mut s.settings.env {
                env.remove(&reset_name);
                if env.is_empty() {
                    s.settings.env = None;
                }
            }
        }),
        needs_app: false,
    })
}

fn agent(id: String) -> Option<D> {
    if id.is_empty() {
        return None;
    }
    let key = format!("agent.{id}");
    let (read_id, write_id, reset_id) = (id.clone(), id.clone(), id);
    Some(D {
        key: key.clone().into(),
        kind: SettingKind::Text,
        group: "Agents",
        applies: SettingApplies::Now,
        default: SettingValue::Null,
        read: Box::new(move |s| {
            let agents = s.settings.agents.as_deref().unwrap_or_default();
            optional(agents.iter().find(|a| a.id == read_id).map(|a| &a.command))
        }),
        write: Box::new(move |s, raw, context| {
            let ids = context
                .agent_ids
                .as_ref()
                .ok_or_else(|| check::needs_app(&key))?;
            if !ids.contains(&write_id) {
                return Err(no_such_agent(&key, ids));
            }
            let command = check::text(&key, raw)?;
            let agents = s.settings.agents.get_or_insert_default();
            match agents.iter_mut().find(|a| a.id == write_id) {
                Some(agent) => agent.command = command,
                None => agents.push(ProjectAgent {
                    id: write_id.clone(),
                    command,
                }),
            }
            Ok(())
        }),
        reset: Box::new(move |s| {
            if let Some(agents) = &mut s.settings.agents {
                agents.retain(|a| a.id != reset_id);
                if agents.is_empty() {
                    s.settings.agents = None;
                }
            }
        }),
        needs_app: true,
    })
}

fn no_such_agent(key: &str, ids: &[String]) -> SettingRefusal {
    SettingRefusal(format!("{key}: no such agent (agents: {})", ids.join(", ")))
}

fn descriptor(raw_key: &str, agent_ids: Option<&[String]>) -> Result<Found, SettingRefusal> {
    if let Some(found) = lookup(raw_key, agent_ids) {
        return Ok(found);
    }
    let key = raw_key.to_lowercase();
    if key.starts_with("env.") {
        return Err(SettingRefusal(format!(
            "{raw_key}: not an environment variable name"
        )));
    }
    if key.starts_with("agent.") {
        return Err(no_such_agent(raw_key, agent_ids.unwrap_or_default()));
    }
    if app_descriptor(&key).is_some() || key.starts_with(GHOSTTY_PREFIX) {
        return Err(SettingRefusal(format!(
            "{key} is an app setting: drop --project"
        )));
    }
    Err(SettingRefusal(format!("{raw_key}: not a project setting")))
}

/// `list` (all, or what is off its default) or `get <key>`. `palette`: the
/// ids `color` takes, listed as its choices.
pub fn report(
    state: &ProjectConfigState,
    project: &ProjectRef,
    all: bool,
    key: Option<&str>,
    palette: &[String],
) -> Result<ConfigReport, SettingRefusal> {
    let mut settings = match key {
        Some(key) => vec![entry(&*descriptor(key, None)?, state, false)],
        None => {
            let mut entries: Vec<Entry> = PROJECT
                .iter()
                .filter(|d| {
                    all || (d.read)(state) != SettingValue::Null || d.default == SettingValue::Null
                })
                .map(|d| entry(d, state, false))
                .collect();
            let env = state.settings.env.iter().flat_map(|e| e.keys());
            entries.extend(
                env.filter_map(|name| lookup(&format!("env.{name}"), None))
                    .map(|d| entry(&d, state, true)),
            );
            let agents = state.settings.agents.iter().flatten();
            entries.extend(
                agents
                    .filter_map(|a| lookup(&format!("agent.{}", a.id), None))
                    .map(|d| entry(&d, state, false)),
            );
            entries.retain(|e| all || !e.is_default);
            entries
        }
    };
    if !palette.is_empty() {
        for e in settings.iter_mut().filter(|e| e.key == "color") {
            e.choices = Some(palette.to_vec());
        }
    }
    Ok(ConfigReport {
        scope: "project".into(),
        project: Some(project.clone()),
        settings,
        message: None,
    })
}

/// `set` or `unset` worked out: the settings to save, what the app must do,
/// and what to say.
pub fn apply(
    command: &ConfigCommand,
    state: &ProjectConfigState,
    context: &Context,
) -> Result<(ProjectSettings, Option<ProjectAction>, String), SettingRefusal> {
    let action_word = command.action.word();
    let raw_key = command.key.as_deref().map(swift_trim).unwrap_or("");
    if raw_key.is_empty() {
        return Err(SettingRefusal(format!(
            "which setting? zetty config {action_word} --project <name> <key>"
        )));
    }
    let d = descriptor(raw_key, context.agent_ids.as_deref())?;
    let key = d.key.to_string();
    let name = &state.project_name;
    if command.add {
        return Err(SettingRefusal(
            "--add is for bind, copy-bind and ghostty.<key>".into(),
        ));
    }
    if !matches!(command.action, Action::Set | Action::Unset) {
        return Err(SettingRefusal(format!(
            "{action_word} changes nothing; ask for set or unset"
        )));
    }
    let raw = match command.action {
        Action::Set => Some(value(command, &key)?),
        _ => None,
    };
    if let Some(raw) = raw {
        check::one_line(&key, raw)?;
    }

    if ACTION_KEYS.contains(&key.as_str()) {
        if !context.app {
            return Err(check::needs_app(&key));
        }
        let action = project_action(&key, raw, state)?;
        return Ok((
            state.settings.clone(),
            action,
            action_message(&key, raw, state),
        ));
    }

    let mut next = state.clone();
    match raw {
        Some(raw) => (d.write)(&mut next, raw, context)?,
        None => (d.reset)(&mut next),
    }
    let value = (d.read)(&next);
    let secret = key.starts_with("env.");
    let global = global_value(&key, &state.global);
    let following = value == SettingValue::Null && global != SettingValue::Null;
    let shown = if following {
        format!("follows the app's setting ({})", global.display())
    } else if value == SettingValue::Null {
        "unset".into()
    } else if secret {
        "set".into()
    } else {
        value.display()
    };
    let message = if next.settings == state.settings {
        if following {
            format!("{name}: {key} already {shown}")
        } else {
            format!("{name}: {key} is already {shown}")
        }
    } else if value == SettingValue::Null || secret {
        format!("{name}: {key} {shown}")
    } else {
        format!("{name}: {key} = {shown}")
    };
    Ok((next.settings, None, message))
}

fn project_action(
    key: &str,
    raw: Option<&str>,
    state: &ProjectConfigState,
) -> Result<Option<ProjectAction>, SettingRefusal> {
    let name = &state.project_name;
    let on = |raw: Option<&str>| {
        raw.map(|r| check::bool(key, r))
            .transpose()
            .map(|v| v.unwrap_or(false))
    };
    match key {
        "layout" => {
            let capture = raw
                .map(|r| check::choice("layout", r, &strings(&LAYOUT)))
                .transpose()?;
            if capture.as_deref() == Some("capture") {
                return Ok(Some(ProjectAction::CaptureLayout));
            }
            // Only the repo file's layout is the project's; the global
            // default is Settings' to change.
            if !state.layout.starts_with(REPO_LAYOUT_PREFIX) {
                return Err(SettingRefusal(format!(
                    "{name} has no layout in .zetty/project.json to clear"
                )));
            }
            Ok(Some(ProjectAction::ClearLayout))
        }
        "server-panes" => {
            let current = state.server_panes.ok_or_else(|| {
                SettingRefusal(
                    "server-panes needs zetty-server on (and not a scratch project)".into(),
                )
            })?;
            let on = on(raw)?;
            Ok((on != current).then_some(ProjectAction::ServerPanes { on }))
        }
        _ => {
            if state.server_switching {
                return Err(SettingRefusal(format!(
                    "{name} is switching to or from Zetty's server: wait for it \
                     (zetty config get --project {} server-project)",
                    shell_word(name)
                )));
            }
            let current = state.server_project.ok_or_else(|| {
                SettingRefusal(
                    "server-project needs zetty-server on (and not Home or a scratch project)"
                        .into(),
                )
            })?;
            let on = on(raw)?;
            Ok((on != current).then_some(ProjectAction::ServerProject { on }))
        }
    }
}

fn action_message(key: &str, raw: Option<&str>, state: &ProjectConfigState) -> String {
    let name = &state.project_name;
    let on = raw.and_then(parse_bool).unwrap_or(false);
    match key {
        "layout" if raw.is_some_and(|r| r.to_lowercase() == "capture") => {
            format!("{name}: layout captured into .zetty/project.json")
        }
        "layout" => format!("{name}: layout cleared from .zetty/project.json"),
        "server-panes" if state.server_panes == Some(on) => {
            format!("{name}: server-panes is already {on}")
        }
        "server-panes" => format!("{name}: server-panes = {on}"),
        _ if state.server_project == Some(on) => format!("{name}: server-project is already {on}"),
        _ if on => format!("switching {name} to Zetty's server"),
        _ => format!("taking {name} back from Zetty's server"),
    }
}

fn value<'a>(command: &'a ConfigCommand, key: &str) -> Result<&'a str, SettingRefusal> {
    match command.value.as_deref() {
        Some(v) if !swift_trim(v).is_empty() => Ok(v),
        _ => Err(SettingRefusal(format!(
            "{key}: needs a value (zetty config unset --project <name> {key} to clear it)"
        ))),
    }
}

fn entry(d: &D, state: &ProjectConfigState, mask: bool) -> Entry {
    let value = (d.read)(state);
    if mask && value != SettingValue::Null {
        let hidden = SettingValue::String(MASKED.into());
        return Entry {
            value: hidden.clone(),
            effective: hidden,
            is_default: false,
            ..d.entry(state, None)
        };
    }
    let effective = if value == SettingValue::Null {
        global_value(&d.key, &state.global)
    } else {
        value
    };
    d.entry(state, Some(effective))
}

/// What an override that follows falls back to; null where no one app
/// setting stands behind it (notifications are three keys; an account
/// follows the agent's own login).
fn global_value(key: &str, global: &AppConfig) -> SettingValue {
    match key {
        "appearance" => SettingValue::String(global.appearance.word().into()),
        "theme-dark" => SettingValue::String(global.theme_dark.clone()),
        "theme-light" => SettingValue::String(global.theme_light.clone()),
        "preserve-sessions" => SettingValue::Bool(global.preserve_sessions),
        "auto-hibernate" => SettingValue::Bool(global.hibernate_after > 0.0),
        _ => SettingValue::Null,
    }
}
