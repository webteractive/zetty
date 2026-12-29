//! The config bridge's JSON, one sample per variant in `samples/`
//! (`<kind>-<variant>.json`), read by these tests and by the app's Swift
//! tests: both sides agree on every message. `ZETTY_WRITE_SAMPLES=1`
//! writes them from the values below.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use zetty_config::app_config::{AppConfig, GhosttyDirective};
use zetty_config::app_editor::plan;
use zetty_config::bridge::{
    ConfigEvent, ConfigReply, ConfigRequest, WindowAnswer, WindowRequest, pure, snapshot,
};
use zetty_config::descriptors::{Account, Context};
use zetty_config::layout::{
    LayoutSource, LayoutTemplate, ResolvedLayout, TemplateCommand, TemplateNode, TemplateTab,
};
use zetty_config::project::{ProjectSettings, ProjectSettingsFile, resolve};
use zetty_config::project_editor::ProjectConfigState;
use zetty_config::report::{Action, ConfigCommand, ProjectRef};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples")
}

fn context() -> Context {
    Context {
        app: true,
        dark_schemes: Some(vec!["Zetty Dark".into()]),
        light_schemes: Some(vec!["Zetty Light".into()]),
        palette: Some(vec!["sky".into(), "rose".into()]),
        accounts: Some(vec![Account {
            id: "a1".into(),
            name: "work".into(),
        }]),
        agent_ids: Some(vec!["claude".into(), "codex".into()]),
        icon_exists: None,
    }
}

fn state() -> ProjectConfigState {
    ProjectConfigState {
        project_name: "web".into(),
        settings: ProjectSettings {
            env: Some(BTreeMap::from([("A".into(), "1".into())])),
            ..Default::default()
        },
        layout: "None".into(),
        server_panes: Some(false),
        server_project: Some(false),
        global: AppConfig::default(),
        server_switching: false,
    }
}

fn web() -> ProjectRef {
    ProjectRef {
        id: "1a2b3c4d".into(),
        name: "web".into(),
    }
}

fn command(key: &str, value: &str, project: bool) -> ConfigCommand {
    ConfigCommand {
        key: Some(key.into()),
        value: Some(value.into()),
        project: project.then(|| "web".into()),
        ..ConfigCommand::new(Action::Set)
    }
}

fn template(dir: &str) -> LayoutTemplate {
    LayoutTemplate {
        schema_version: 1,
        tabs: vec![TemplateTab {
            root: TemplateNode::Pane {
                working_dir: dir.into(),
                command: Some("npm run dev".into()),
            },
        }],
    }
}

fn commands() -> Vec<TemplateCommand> {
    vec![TemplateCommand {
        working_dir: ".".into(),
        command: "npm run dev".into(),
    }]
}

fn fifteen_minutes() -> AppConfig {
    AppConfig {
        hibernate_after: 900.0,
        ..AppConfig::default()
    }
}

fn requests() -> Vec<ConfigRequest> {
    use ConfigRequest::*;
    vec![
        Describe,
        ReportConfig {
            config: fifteen_minutes(),
            all: false,
            key: Some("hibernate-after".into()),
        },
        ResolveProject {
            settings: Some(ProjectSettings {
                notifications_override: Some(false),
                ..Default::default()
            }),
            fallback_name: "web".into(),
            global: AppConfig::default(),
        },
        ReportProject {
            state: state(),
            project: web(),
            all: false,
            key: None,
            palette: vec!["sky".into(), "rose".into()],
        },
        PlanProjectEdit {
            command: command("color", "sky", true),
            state: state(),
            context: context(),
        },
        HomePathValue {
            path: "/Users/me/work".into(),
            home: "/Users/me".into(),
        },
        CaptureLayout {
            template: template("/Users/me/web"),
            root: "/Users/me/web".into(),
        },
        SanitizeEnv {
            env: BTreeMap::from([("A".into(), "1".into()), ("BAD=".into(), "x".into())]),
        },
        GhosttyLines {
            text: "font-size = 15\nhibernate-after = 2h\n".into(),
        },
        LoadConfig,
        PlanConfigEdit {
            command: command("hibernate-after", "15m", false),
            context: context(),
        },
        CommitConfig {
            config: fifteen_minutes(),
            seq: 7,
        },
        SetValues {
            values: vec![("appearance".into(), "dark".into())],
            context: context(),
        },
        LoadProjectSettings,
        SaveProjectSettings {
            root: "/Users/me/web".into(),
            is_home: false,
            settings: ProjectSettings {
                color: Some("sky".into()),
                ..Default::default()
            },
        },
        ResolveLayout {
            root: "/Users/me/web".into(),
        },
        ResolveTemplate {
            template: template("api"),
            root: "/Users/me/web".into(),
            source: LayoutSource::GlobalDefault,
        },
        WriteRepoLayout {
            root: "/Users/me/web".into(),
            template: Some(template(".")),
        },
        ApproveCommands {
            key: "/Users/me/web".into(),
            project_name: "web".into(),
            source: LayoutSource::RepoFile,
            commands: commands(),
        },
        WindowAnswer {
            ask: 1,
            answer: zetty_config::bridge::WindowAnswer::Trust { run: true },
        },
    ]
}

fn replies() -> Vec<ConfigReply> {
    use ConfigReply::*;
    let mut settings = ProjectSettingsFile::default();
    settings.set(
        "/Users/me/web",
        zetty_config::project::ProjectSettings {
            color: Some("sky".into()),
            ..Default::default()
        },
    );
    let planned = plan(
        &command("hibernate-after", "15m", false),
        &AppConfig::default(),
        &context(),
    )
    .unwrap();
    vec![
        pure(ConfigRequest::Describe),
        pure(ConfigRequest::ReportConfig {
            config: fifteen_minutes(),
            all: false,
            key: None,
        }),
        ResolvedProject {
            resolved: resolve(None, "web", &AppConfig::default()),
        },
        pure(ConfigRequest::PlanProjectEdit {
            command: command("color", "sky", true),
            state: state(),
            context: context(),
        }),
        HomePath {
            value: Some("~/work".into()),
        },
        Layout {
            template: template("."),
        },
        Env {
            env: BTreeMap::from([("A".into(), "1".into())]),
        },
        GhosttyLines {
            directives: vec![GhosttyDirective {
                key: "font-size".into(),
                value: "15".into(),
            }],
            issues: vec!["hibernate-after is a Zetty setting, not a terminal one".into()],
        },
        Config {
            snapshot: snapshot(3, fifteen_minutes(), "/Users/me"),
        },
        ConfigPlanned { planned, seq: 3 },
        Refused {
            message: "theme-dark needs the Zetty app to check it".into(),
        },
        Stale,
        ProjectSettings { file: settings },
        LayoutResolved {
            resolved: Some(ResolvedLayout {
                template: template("/Users/me/web"),
                source: LayoutSource::RepoFile,
            }),
            commands: commands(),
            status: "Repo file — 1 tab".into(),
        },
        Approval { run: true },
        Done,
        Error {
            message: "the config file was not saved: Permission denied (os error 13)".into(),
        },
    ]
}

fn events() -> Vec<ConfigEvent> {
    vec![ConfigEvent::ConfigChanged {
        snapshot: snapshot(4, fifteen_minutes(), "/Users/me"),
    }]
}

const REQUESTS: &[&str] = ConfigRequest::TYPES;
const REPLIES: &[&str] = &[
    "descriptors",
    "report",
    "resolved_project",
    "project_planned",
    "home_path",
    "layout",
    "env",
    "ghostty_lines",
    "config",
    "config_planned",
    "refused",
    "stale",
    "project_settings",
    "layout_resolved",
    "approval",
    "done",
    "error",
];

/// (file kind, the field naming the variant, variants)
const KINDS: &[(&str, &str, &[&str])] = &[
    ("config-request", "type", REQUESTS),
    ("config-reply", "type", REPLIES),
    ("config-event", "type", &["config_changed"]),
    ("window-request", "kind", &["trust_commands"]),
    ("window-answer", "kind", &["trust"]),
];

fn values() -> Vec<(&'static str, Value)> {
    let to = |v: &dyn erased::ToValue| v.value();
    let mut out: Vec<(&str, Value)> = Vec::new();
    out.extend(requests().iter().map(|r| ("config-request", to(r))));
    out.extend(replies().iter().map(|r| ("config-reply", to(r))));
    out.extend(events().iter().map(|e| ("config-event", to(e))));
    out.push((
        "window-request",
        to(&WindowRequest::TrustCommands {
            project_name: "web".into(),
            commands: commands(),
        }),
    ));
    out.push(("window-answer", to(&WindowAnswer::Trust { run: true })));
    out
}

mod erased {
    pub trait ToValue {
        fn value(&self) -> serde_json::Value;
    }
    impl<T: serde::Serialize> ToValue for T {
        fn value(&self) -> serde_json::Value {
            serde_json::to_value(self).unwrap()
        }
    }
}

fn sample(kind: &str, variant: &str) -> Value {
    let path = dir().join(format!("{kind}-{variant}.json"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Writes the samples when asked; a no-op otherwise.
#[test]
fn write_samples_when_asked() {
    if std::env::var_os("ZETTY_WRITE_SAMPLES").is_none() {
        return;
    }
    std::fs::create_dir_all(dir()).unwrap();
    for (kind, value) in values() {
        let field = KINDS.iter().find(|(k, _, _)| *k == kind).unwrap().1;
        let variant = value[field].as_str().unwrap().to_owned();
        let text = serde_json::to_string_pretty(&value).unwrap() + "\n";
        std::fs::write(dir().join(format!("{kind}-{variant}.json")), text).unwrap();
    }
}

#[test]
fn every_variant_has_a_sample() {
    let mut want: Vec<String> = KINDS
        .iter()
        .flat_map(|(kind, _, variants)| variants.iter().map(move |v| format!("{kind}-{v}.json")))
        .collect();
    want.sort();
    let mut have: Vec<String> = std::fs::read_dir(dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".json"))
        .collect();
    have.sort();
    assert_eq!(have, want);
    // Every variant the code has is listed (a new one fails here first).
    let made: Vec<String> = values()
        .into_iter()
        .map(|(kind, v)| {
            let field = KINDS.iter().find(|(k, _, _)| *k == kind).unwrap().1;
            format!("{kind}-{}.json", v[field].as_str().unwrap())
        })
        .collect();
    let mut made_sorted = made.clone();
    made_sorted.sort();
    assert_eq!(made_sorted, want);
}

/// Read as `T`, written back, and the same JSON; its tag is the variant.
fn round_trips<T: Serialize + DeserializeOwned>(kind: &str, field: &str, variants: &[&str]) {
    for v in variants {
        let json = sample(kind, v);
        assert_eq!(json[field], *v, "{kind}-{v}: its {field}");
        let typed: T =
            serde_json::from_value(json.clone()).unwrap_or_else(|e| panic!("{kind}-{v}: {e}"));
        assert_eq!(serde_json::to_value(&typed).unwrap(), json, "{kind}-{v}");
    }
}

#[test]
fn every_sample_round_trips() {
    round_trips::<ConfigRequest>("config-request", "type", REQUESTS);
    round_trips::<ConfigReply>("config-reply", "type", REPLIES);
    round_trips::<ConfigEvent>("config-event", "type", &["config_changed"]);
    round_trips::<WindowRequest>("window-request", "kind", &["trust_commands"]);
    round_trips::<WindowAnswer>("window-answer", "kind", &["trust"]);
}

/// The app's control-keys test reads this sample as the descriptors' truth.
#[test]
fn the_descriptors_sample_is_current() {
    let now = serde_json::to_value(pure(ConfigRequest::Describe)).unwrap();
    assert_eq!(sample("config-reply", "descriptors"), now);
}

/// One `zcore_call` takes both cores' requests, told apart by `type`.
#[test]
fn request_type_names_are_disjoint_from_the_agent_cores() {
    let agent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../zetty-agent-core/samples");
    let names: Vec<String> = std::fs::read_dir(agent)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter_map(|n| {
            n.strip_prefix("core-request-")?
                .strip_suffix(".json")
                .map(str::to_owned)
        })
        .collect();
    assert!(names.len() > 20, "{names:?}");
    for ours in ConfigRequest::TYPES {
        assert!(
            !names.iter().any(|n| n == ours),
            "{ours} is also an agent core request"
        );
    }
}
