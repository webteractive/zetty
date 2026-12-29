//! Twins of the app's ProjectSettingsTests (the canonical key is Task 6's),
//! ProjectSettingsAccountTests and ProjectSettingsResolverTests, and the
//! settings file Swift wrote.

mod common;

use std::collections::BTreeMap;

use common::fixture;
use zetty_config::app_config::AppConfig;
use zetty_config::json::to_swift_pretty;
use zetty_config::project::{
    HOME_KEY, ProjectAgent, ProjectSettings, ProjectSettingsFile, resolve,
};

fn round(s: &ProjectSettings) -> ProjectSettings {
    serde_json::from_str(&serde_json::to_string(s).unwrap()).unwrap()
}

fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

// ProjectSettingsTests

#[test]
fn project_settings_round_trips_through_json() {
    let s = ProjectSettings {
        name: Some("API".into()),
        color: Some("teal".into()),
        icon: Some("server.rack".into()),
        preserve_sessions_override: Some(true),
        notifications_override: Some(false),
        ..Default::default()
    };
    assert_eq!(round(&s), s);
}

#[test]
fn project_settings_decodes_forward_compatibly() {
    let d: ProjectSettings = serde_json::from_str(r#"{"name":"API","futureField":42}"#).unwrap();
    assert_eq!(d.name.as_deref(), Some("API"));
    assert_eq!(d.preserve_sessions_override, None);
}

#[test]
fn project_settings_is_empty_when_all_nil() {
    assert!(ProjectSettings::default().is_empty());
    assert!(
        !ProjectSettings {
            name: Some("x".into()),
            ..Default::default()
        }
        .is_empty()
    );
    assert!(
        !ProjectSettings {
            notifications_override: Some(false),
            ..Default::default()
        }
        .is_empty()
    );
    assert!(
        !ProjectSettings {
            broadcast_scope: Some("project".into()),
            ..Default::default()
        }
        .is_empty()
    );
}

#[test]
fn project_settings_persists_broadcast_scope() {
    let s = ProjectSettings {
        broadcast_scope: Some("agents".into()),
        ..Default::default()
    };
    assert_eq!(round(&s).broadcast_scope.as_deref(), Some("agents"));
}

/// The lookup half; the key's canonical form is Task 6's (`files.rs`).
#[test]
fn settings_file_lookup_uses_canonical_keys() {
    let mut file = ProjectSettingsFile::default();
    file.set(
        "/Users/me/AI/zetty",
        ProjectSettings {
            name: Some("Zetty".into()),
            ..Default::default()
        },
    );
    assert_eq!(
        file.get("/Users/me/AI/zetty")
            .and_then(|s| s.name.as_deref()),
        Some("Zetty")
    );
}

#[test]
fn settings_file_drops_empty_entries() {
    let mut file = ProjectSettingsFile::default();
    file.set(
        "/a",
        ProjectSettings {
            name: Some("X".into()),
            ..Default::default()
        },
    );
    file.set("/a", ProjectSettings::default());
    assert!(file.get("/a").is_none());
    assert!(file.settings.is_empty());
}

#[test]
fn any_preserve_override_on_detects_only_true() {
    let mut file = ProjectSettingsFile::default();
    assert!(!file.any_preserve_override_on());
    file.set(
        "/a",
        ProjectSettings {
            preserve_sessions_override: Some(false),
            ..Default::default()
        },
    );
    assert!(!file.any_preserve_override_on());
    file.set(
        "/b",
        ProjectSettings {
            preserve_sessions_override: Some(true),
            ..Default::default()
        },
    );
    assert!(file.any_preserve_override_on());
}

/// The text half (the disk half is Task 6's store): what was written reads
/// back, and an unreadable file reads as empty rather than failing.
#[test]
fn store_round_trips_and_tolerates_missing_or_corrupt_file() {
    let mut file = ProjectSettingsFile::default();
    file.set(
        "/work/api",
        ProjectSettings {
            name: Some("API".into()),
            color: Some("sky".into()),
            ..Default::default()
        },
    );
    assert_eq!(ProjectSettingsFile::read(&file.to_json()), file);
    assert_eq!(
        ProjectSettingsFile::read("not json"),
        ProjectSettingsFile::default()
    );
    assert_eq!(
        ProjectSettingsFile::read(""),
        ProjectSettingsFile::default()
    );
}

#[test]
fn project_settings_carries_appearance_and_theme_overrides() {
    let s = ProjectSettings {
        appearance_override: Some("dark".into()),
        theme_dark_override: Some("Ember".into()),
        theme_light_override: Some("Sakura".into()),
        ..Default::default()
    };
    assert!(!s.is_empty());
    let d = round(&s);
    assert_eq!(d.appearance_override.as_deref(), Some("dark"));
    assert_eq!(d.theme_dark_override.as_deref(), Some("Ember"));
    assert_eq!(d.theme_light_override.as_deref(), Some("Sakura"));
    let legacy: ProjectSettings = serde_json::from_str(r#"{"themeOverride":"Ember"}"#).unwrap();
    assert!(legacy.is_empty());
}

#[test]
fn project_settings_carries_env() {
    let s = ProjectSettings {
        env: Some(env(&[("API_KEY", "abc 123"), ("DB_URL", "postgres://x")])),
        ..Default::default()
    };
    assert!(!s.is_empty());
    assert_eq!(round(&s).env.unwrap()["API_KEY"], "abc 123");
}

#[test]
fn project_settings_round_trips_agents() {
    let s = ProjectSettings {
        agents: Some(vec![
            ProjectAgent {
                id: "claude".into(),
                command: "claude".into(),
            },
            ProjectAgent {
                id: "cursor".into(),
                command: "cursor-agent".into(),
            },
        ]),
        ..Default::default()
    };
    assert_eq!(round(&s).agents, s.agents);
    assert!(!s.is_empty());
}

#[test]
fn project_settings_agents_nil_stays_empty() {
    assert_eq!(ProjectSettings::default().agents, None);
    assert!(ProjectSettings::default().is_empty());
}

#[test]
fn project_settings_tolerant_decode_without_agents() {
    let d: ProjectSettings = serde_json::from_str(r#"{"name":"X"}"#).unwrap();
    assert_eq!(d.name.as_deref(), Some("X"));
    assert_eq!(d.agents, None);
}

#[test]
fn project_settings_round_trips_auto_hibernate() {
    let s = ProjectSettings {
        auto_hibernate: Some(false),
        ..Default::default()
    };
    assert_eq!(round(&s).auto_hibernate, Some(false));
    assert_eq!(ProjectSettings::default().auto_hibernate, None);
}

/// Home's settings live under a sentinel, so a project rooted at the home
/// directory never shares them (the key choice itself is WorkspaceModel's).
#[test]
fn home_settings_key_is_sentinel_not_path() {
    assert!(!HOME_KEY.starts_with('/'));
    let mut file = ProjectSettingsFile::default();
    file.set(
        HOME_KEY,
        ProjectSettings {
            name: Some("My Home".into()),
            ..Default::default()
        },
    );
    assert_eq!(
        file.get(HOME_KEY).and_then(|s| s.name.as_deref()),
        Some("My Home")
    );
    assert!(file.get("/Users/me").is_none());
}

// ProjectSettingsAccountTests

#[test]
fn decodes_without_account_id() {
    let d: ProjectSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(d.account_id, None);
    assert!(d.is_empty());
}

#[test]
fn account_id_alone_is_not_an_empty_record() {
    assert!(
        !ProjectSettings {
            account_id: Some("work".into()),
            ..Default::default()
        }
        .is_empty()
    );
    let json = serde_json::to_value(ProjectSettings {
        account_id: Some("work".into()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(json, serde_json::json!({"accountID": "work"}));
}

#[test]
fn resolver_surfaces_the_account_id() {
    let s = ProjectSettings {
        account_id: Some("work".into()),
        ..Default::default()
    };
    assert_eq!(
        resolve(Some(&s), "p", &AppConfig::default())
            .account_id
            .as_deref(),
        Some("work")
    );
}

#[test]
fn resolver_leaves_account_nil_when_unset() {
    assert_eq!(resolve(None, "p", &AppConfig::default()).account_id, None);
}

// ProjectSettingsResolverTests

#[test]
fn resolver_falls_back_to_globals_when_unset() {
    let global = AppConfig {
        preserve_sessions: true,
        notify_sound: true,
        notify_badge: false,
        notify_system: true,
        ..AppConfig::default()
    };
    let r = resolve(None, "zetty", &global);
    assert_eq!(r.name, "zetty");
    assert_eq!(r.color_id, None);
    assert_eq!(r.icon, None);
    assert!(r.preserve_sessions);
    assert!(r.notify_sound);
    assert!(!r.notify_badge);
    assert!(r.notify_system);
}

#[test]
fn resolver_applies_name_override_unless_blank() {
    let named = |n: &str| ProjectSettings {
        name: Some(n.into()),
        ..Default::default()
    };
    assert_eq!(
        resolve(Some(&named("API Server")), "api", &AppConfig::default()).name,
        "API Server"
    );
    assert_eq!(
        resolve(Some(&named("  ")), "api", &AppConfig::default()).name,
        "api"
    );
}

#[test]
fn resolver_preserve_sessions_tri_state() {
    let on = AppConfig {
        preserve_sessions: true,
        ..AppConfig::default()
    };
    let off = AppConfig {
        preserve_sessions: false,
        ..AppConfig::default()
    };
    let with = |v: Option<bool>| ProjectSettings {
        preserve_sessions_override: v,
        ..Default::default()
    };
    assert!(!resolve(Some(&with(Some(false))), "x", &on).preserve_sessions);
    assert!(resolve(Some(&with(Some(true))), "x", &off).preserve_sessions);
    assert!(resolve(Some(&with(None)), "x", &on).preserve_sessions);
}

#[test]
fn resolver_notifications_tri_state() {
    let global = AppConfig {
        notify_sound: true,
        notify_badge: false,
        notify_system: true,
        ..AppConfig::default()
    };
    let with = |v: Option<bool>| ProjectSettings {
        notifications_override: v,
        ..Default::default()
    };
    let off = resolve(Some(&with(Some(false))), "x", &global);
    assert!(!off.notify_sound && !off.notify_badge && !off.notify_system);
    let on = resolve(Some(&with(Some(true))), "x", &global);
    assert!(on.notify_sound && on.notify_badge && on.notify_system);
    let follow = resolve(Some(&with(None)), "x", &global);
    assert!(follow.notify_sound && !follow.notify_badge && follow.notify_system);
}

#[test]
fn resolver_passes_appearance_and_theme_overrides_through() {
    let unset = resolve(None, "x", &AppConfig::default());
    assert_eq!(unset.appearance_override, None);
    assert_eq!(unset.theme_dark_override, None);
    assert_eq!(unset.theme_light_override, None);
    let s = ProjectSettings {
        appearance_override: Some("light".into()),
        theme_dark_override: Some("Ember".into()),
        theme_light_override: Some("Sakura".into()),
        ..Default::default()
    };
    let set = resolve(Some(&s), "x", &AppConfig::default());
    assert_eq!(set.appearance_override.as_deref(), Some("light"));
    assert_eq!(set.theme_dark_override.as_deref(), Some("Ember"));
    assert_eq!(set.theme_light_override.as_deref(), Some("Sakura"));
}

#[test]
fn resolver_returns_empty_env_when_unset_and_map_when_set() {
    assert!(resolve(None, "x", &AppConfig::default()).env.is_empty());
    let s = ProjectSettings {
        env: Some(env(&[("A", "1")])),
        ..Default::default()
    };
    assert_eq!(
        resolve(Some(&s), "x", &AppConfig::default()).env,
        env(&[("A", "1")])
    );
}

// The file Swift wrote.

#[test]
fn a_settings_file_swift_wrote_round_trips_byte_for_byte() {
    for name in ["json/project-settings.json", "json/empty-settings.json"] {
        let text = fixture(name);
        let file: ProjectSettingsFile = serde_json::from_str(&text).unwrap();
        assert_eq!(
            to_swift_pretty(&serde_json::to_value(&file).unwrap()),
            text,
            "{name}"
        );
        assert_eq!(file.to_json(), text, "{name}");
    }
}
