//! Twins of the app's ProjectConfigEditorTests (the two that pick a
//! project stay with WorkspaceModel), the pinned project edits, and what
//! the core refuses without the app (C6).

mod common;

use std::collections::BTreeMap;

use common::{AGENTS, context_for, fixture, test_context};
use serde_json::{Value, json};
use zetty_config::app_config::{AppConfig, AppearanceMode};
use zetty_config::app_editor::plan;
use zetty_config::descriptors::Context;
use zetty_config::project::{ProjectAgent, ProjectSettings};
use zetty_config::project_editor::{
    MASKED, ProjectAction, ProjectConfigState, apply, project_descriptors, report,
};
use zetty_config::report::{Action, ConfigCommand, Entry, ProjectRef};
use zetty_config::value::SettingValue;

fn state_with(settings: ProjectSettings, server: bool, global: AppConfig) -> ProjectConfigState {
    ProjectConfigState {
        project_name: "web".into(),
        settings,
        layout: "None".into(),
        server_panes: server.then_some(false),
        server_project: server.then_some(false),
        global,
        server_switching: false,
    }
}

fn state() -> ProjectConfigState {
    state_with(ProjectSettings::default(), false, AppConfig::default())
}

fn command(action: Action, key: &str, value: Option<&str>) -> ConfigCommand {
    ConfigCommand {
        key: Some(key.into()),
        value: value.map(str::to_owned),
        project: Some("web".into()),
        ..ConfigCommand::new(action)
    }
}

type Applied = (ProjectSettings, Option<ProjectAction>, String);

fn set_in(key: &str, value: &str, s: &ProjectConfigState) -> Result<Applied, String> {
    apply(
        &command(Action::Set, key, Some(value)),
        s,
        &context_for(Some(value)),
    )
    .map_err(|e| e.0)
}

fn set(key: &str, value: &str) -> Applied {
    set_in(key, value, &state()).unwrap()
}

fn refusal_in(key: &str, value: &str, s: &ProjectConfigState) -> String {
    set_in(key, value, s)
        .err()
        .unwrap_or_else(|| panic!("{key} = {value} was taken"))
}

fn refusal(key: &str, value: &str) -> String {
    refusal_in(key, value, &state())
}

fn web() -> ProjectRef {
    ProjectRef {
        id: "1a2b3c4d".into(),
        name: "web".into(),
    }
}

fn entry(s: &ProjectConfigState, key: &str) -> Entry {
    report(s, &web(), false, Some(key), &[])
        .unwrap()
        .settings
        .remove(0)
}

fn with_env(name: &str, value: &str) -> ProjectSettings {
    ProjectSettings {
        env: Some(BTreeMap::from([(name.to_owned(), value.to_owned())])),
        ..Default::default()
    }
}

#[test]
fn follow_clears_an_override() {
    let dark = set("appearance", "dark").0;
    assert_eq!(dark.appearance_override.as_deref(), Some("dark"));
    let s = state_with(dark, false, AppConfig::default());
    assert_eq!(
        set_in("appearance", "follow", &s)
            .unwrap()
            .0
            .appearance_override,
        None
    );
}

#[test]
fn follow_reports_the_global_as_effective() {
    let global = AppConfig {
        appearance: AppearanceMode::Light,
        ..AppConfig::default()
    };
    let e = entry(
        &state_with(ProjectSettings::default(), false, global),
        "appearance",
    );
    assert_eq!(e.value, SettingValue::Null);
    assert_eq!(e.effective, SettingValue::String("light".into()));
    assert_eq!(e.default, SettingValue::Null);
}

#[test]
fn color_must_be_a_palette_id() {
    assert!(refusal("color", "purple").contains("sky, rose"));
}

#[test]
fn icon_must_exist() {
    assert_eq!(refusal("icon", "nope"), "icon: no SF Symbol named \"nope\"");
    assert_eq!(set("icon", "star").0.icon.as_deref(), Some("star"));
}

#[test]
fn account_takes_id_or_name() {
    assert_eq!(set("account", "work").0.account_id.as_deref(), Some("a1"));
    assert_eq!(set("account", "a1").0.account_id.as_deref(), Some("a1"));
    assert_eq!(
        refusal("account", "ghost"),
        "account: no account \"ghost\" (accounts: work)"
    );
}

#[test]
fn env_name_is_checked() {
    assert_eq!(
        refusal("env.9X", "1"),
        "env.9X: not an environment variable name"
    );
    assert_eq!(
        set("env.API_KEY", "s3cret").0,
        with_env("API_KEY", "s3cret")
    );
}

#[test]
fn list_masks_env_values() {
    let s = state_with(with_env("API_KEY", "s3cret"), false, AppConfig::default());
    let listed = report(&s, &web(), false, None, &[]).unwrap().settings;
    let e = listed.iter().find(|e| e.key == "env.API_KEY").unwrap();
    assert_eq!(e.value, SettingValue::String(MASKED.into()));
    assert_eq!(e.effective, SettingValue::String(MASKED.into()));
}

#[test]
fn get_prints_one_env_value() {
    let s = state_with(with_env("API_KEY", "s3cret"), false, AppConfig::default());
    assert_eq!(
        entry(&s, "env.API_KEY").value,
        SettingValue::String("s3cret".into())
    );
}

#[test]
fn unset_env_removes_it() {
    let s = state_with(with_env("API_KEY", "s3cret"), false, AppConfig::default());
    let r = apply(
        &command(Action::Unset, "env.API_KEY", None),
        &s,
        &test_context(),
    )
    .unwrap();
    assert_eq!(r.0.env, None);
}

#[test]
fn agent_id_must_be_in_the_catalog() {
    assert!(refusal("agent.nope", "x").starts_with("agent.nope: no such agent"));
    let agents = set("agent.claude", "claude --resume").0.agents;
    assert_eq!(
        agents,
        Some(vec![ProjectAgent {
            id: "claude".into(),
            command: "claude --resume".into()
        }])
    );
}

#[test]
fn agent_ids_come_from_the_context() {
    let context = Context {
        agent_ids: Some(vec!["one".into(), "two".into()]),
        ..test_context()
    };
    let r = apply(
        &command(Action::Set, "agent.claude", Some("x")),
        &state(),
        &context,
    )
    .unwrap_err();
    assert_eq!(r.0, "agent.claude: no such agent (agents: one, two)");
    assert!(
        apply(
            &command(Action::Set, "agent.two", Some("x")),
            &state(),
            &context
        )
        .is_ok()
    );
    assert_eq!(
        refusal("agent.x", "y"),
        format!("agent.x: no such agent (agents: {})", AGENTS.join(", "))
    );
}

#[test]
fn layout_is_an_action() {
    let r = set("layout", "capture");
    assert_eq!(r.1, Some(ProjectAction::CaptureLayout));
    assert_eq!(r.0, ProjectSettings::default());
    assert!(refusal("layout", "edit").contains("capture, clear"));
}

#[test]
fn server_keys_need_the_server() {
    assert_eq!(
        refusal("server-project", "true"),
        "server-project needs zetty-server on (and not Home or a scratch project)"
    );
}

#[test]
fn server_project_is_an_action() {
    let r = set_in(
        "server-project",
        "true",
        &state_with(ProjectSettings::default(), true, AppConfig::default()),
    )
    .unwrap();
    assert_eq!(r.1, Some(ProjectAction::ServerProject { on: true }));
    assert_eq!(r.2, "switching web to Zetty's server");
}

#[test]
fn app_key_with_project_is_refused() {
    assert_eq!(
        refusal("zetty-server", "true"),
        "zetty-server is an app setting: drop --project"
    );
}

#[test]
fn project_key_without_project_is_refused() {
    let c = ConfigCommand {
        key: Some("color".into()),
        value: Some("sky".into()),
        ..ConfigCommand::new(Action::Set)
    };
    let r = plan(&c, &AppConfig::default(), &test_context()).unwrap_err();
    assert_eq!(r.0, "color is a project setting: add --project <name>");
}

#[test]
fn follow_says_what_it_follows() {
    let global = AppConfig {
        appearance: AppearanceMode::Light,
        ..AppConfig::default()
    };
    let s = state_with(
        ProjectSettings {
            appearance_override: Some("dark".into()),
            ..Default::default()
        },
        false,
        global,
    );
    assert_eq!(
        set_in("appearance", "follow", &s).unwrap().2,
        "web: appearance follows the app's setting (light)"
    );
}

#[test]
fn following_already_reads_plainly() {
    let r = apply(
        &command(Action::Unset, "appearance", None),
        &state(),
        &test_context(),
    )
    .unwrap();
    assert_eq!(
        r.2,
        "web: appearance already follows the app's setting (system)"
    );
}

#[test]
fn a_line_break_in_a_project_value_is_refused() {
    assert_eq!(refusal("name", "web\napi"), "name: a value is one line");
    assert_eq!(
        refusal("env.TOKEN", "a\r\nb"),
        "env.TOKEN: a value is one line"
    );
}

#[test]
fn a_running_server_switch_shows_and_refuses() {
    let mut s = state_with(ProjectSettings::default(), true, AppConfig::default());
    s.server_switching = true;
    assert_eq!(
        refusal_in("server-project", "false", &s),
        "web is switching to or from Zetty's server: wait for it (zetty config get --project web server-project)"
    );
    assert_eq!(
        entry(&s, "server-project").value,
        SettingValue::String("switching".into())
    );
}

#[test]
fn clearing_a_layout_that_is_not_there_says_so() {
    assert_eq!(
        refusal("layout", "clear"),
        "web has no layout in .zetty/project.json to clear"
    );
    let mut s = state();
    s.layout = "Repo file — 2 tabs".into();
    let r = set_in("layout", "clear", &s).unwrap();
    assert_eq!(r.1, Some(ProjectAction::ClearLayout));
    assert_eq!(r.2, "web: layout cleared from .zetty/project.json");
}

#[test]
fn color_lists_the_palette_it_takes() {
    let palette = ["sky".to_owned(), "rose".to_owned()];
    let e = report(&state(), &web(), false, Some("color"), &palette)
        .unwrap()
        .settings
        .remove(0);
    assert_eq!(e.choices, Some(palette.to_vec()));
}

/// What only the app can check is refused without it (C6); what needs no
/// check is not.
#[test]
fn project_app_only_keys_are_refused_without_the_app() {
    let none = Context::default();
    let server = state_with(ProjectSettings::default(), true, AppConfig::default());
    for (key, value) in [
        ("color", "sky"),
        ("icon", "star"),
        ("account", "work"),
        ("agent.claude", "claude"),
        ("theme-dark", "Zetty Dark"),
        ("layout", "capture"),
        ("server-panes", "true"),
        ("server-project", "true"),
    ] {
        let r = apply(&command(Action::Set, key, Some(value)), &server, &none).unwrap_err();
        assert_eq!(r.0, format!("{key} needs the Zetty app to check it"));
    }
    for key in ["layout", "server-project"] {
        let r = apply(&command(Action::Unset, key, None), &server, &none).unwrap_err();
        assert_eq!(r.0, format!("{key} needs the Zetty app to check it"));
    }
    for (key, value) in [
        ("name", "Web"),
        ("env.A", "1"),
        ("notifications", "off"),
        ("broadcast", "tab"),
        ("theme-dark", "follow"),
    ] {
        assert!(
            apply(&command(Action::Set, key, Some(value)), &server, &none).is_ok(),
            "{key}"
        );
    }
    for key in ["color", "icon", "account", "agent.claude", "theme-dark"] {
        assert!(
            apply(&command(Action::Unset, key, None), &server, &none).is_ok(),
            "unset {key}"
        );
    }
}

#[test]
fn project_descriptors_match_the_swift_fixture() {
    let pinned: Value = serde_json::from_str(&fixture("descriptors.json")).unwrap();
    let ours: Vec<Value> = project_descriptors()
        .iter()
        .map(|d| serde_json::to_value(d.info()).unwrap())
        .collect();
    assert_eq!(Value::Array(ours), pinned["project"]);
}

fn action_name(action: &Option<ProjectAction>) -> Value {
    match action {
        None => Value::Null,
        Some(ProjectAction::CaptureLayout) => json!("capture-layout"),
        Some(ProjectAction::ClearLayout) => json!("clear-layout"),
        Some(ProjectAction::ServerPanes { on }) => json!(format!("server-panes:{on}")),
        Some(ProjectAction::ServerProject { on }) => json!(format!("server-project:{on}")),
    }
}

#[test]
fn project_edits_match_the_swift_fixtures() {
    let text = fixture("project-edits.jsonl");
    let mut count = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let row: Value = serde_json::from_str(line).unwrap();
        let case = &row["case"];
        let name = case["name"].as_str().unwrap();
        let command: ConfigCommand = serde_json::from_value(case["command"].clone()).unwrap();
        let project: ProjectRef = serde_json::from_value(case["project"].clone()).unwrap();
        let palette: Vec<String> =
            serde_json::from_value(case["palette"].clone()).unwrap_or_default();
        let s = &case["state"];
        let state = ProjectConfigState {
            project_name: s["projectName"].as_str().unwrap_or("").into(),
            settings: serde_json::from_value(s["settings"].clone()).unwrap(),
            layout: s["layout"].as_str().unwrap_or("").into(),
            server_panes: s["serverPanes"].as_bool(),
            server_project: s["serverProject"].as_bool(),
            global: AppConfig::parse(s["global"].as_str().unwrap_or("")),
            server_switching: s["serverSwitching"].as_bool().unwrap_or(false),
        };
        let ours = match command.action {
            Action::List | Action::Get => {
                match report(
                    &state,
                    &project,
                    command.all,
                    command.key.as_deref(),
                    &palette,
                ) {
                    Ok(r) => json!({"report": serde_json::to_value(r).unwrap()}),
                    Err(e) => json!({"refusal": e.0}),
                }
            }
            Action::Set | Action::Unset => {
                match apply(&command, &state, &context_for(command.value.as_deref())) {
                    Ok((settings, action, message)) => json!({
                        "settings": serde_json::to_value(settings).unwrap(),
                        "action": action_name(&action),
                        "message": message,
                    }),
                    Err(e) => json!({"refusal": e.0}),
                }
            }
        };
        assert_eq!(ours, row["result"], "{name}");
        count += 1;
    }
    assert!(count >= 55, "{count} cases");
}

/// The app editor names project keys from a list of its own; it must stay
/// the project descriptors' keys.
#[test]
fn project_keys_match_the_project_descriptors() {
    let keys: Vec<&str> = project_descriptors().iter().map(|d| &*d.key).collect();
    assert_eq!(keys, zetty_config::descriptors::PROJECT_KEYS);
}
