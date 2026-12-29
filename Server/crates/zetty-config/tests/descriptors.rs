//! Twins of the app's AppSettingKeysTests, and the descriptors Swift pinned.

mod common;

use common::{fixture, test_context};
use zetty_config::app_config::{AppConfig, PARSED_KEYS};
use zetty_config::descriptors::{Descriptor, app_descriptor, app_descriptors};
use zetty_config::value::SettingValue;

fn key(name: &str) -> &'static Descriptor<AppConfig> {
    app_descriptor(name).unwrap_or_else(|| panic!("no descriptor for {name}"))
}

fn written(name: &str, raw: &str, to: AppConfig) -> AppConfig {
    let mut c = to;
    (key(name).write)(&mut c, raw, &test_context()).unwrap();
    c
}

fn fresh(name: &str, raw: &str) -> AppConfig {
    written(name, raw, AppConfig::default())
}

// Replaces the Swift test that read the `case` labels of `parse`.
#[test]
fn every_parsed_key_has_a_descriptor() {
    assert!(PARSED_KEYS.len() >= 36);
    for name in PARSED_KEYS {
        assert!(app_descriptor(name).is_some(), "no descriptor for {name}");
    }
    assert_eq!(app_descriptors().len(), PARSED_KEYS.len());
}

#[test]
fn descriptors_match_the_swift_fixture() {
    let pinned: serde_json::Value = serde_json::from_str(&fixture("descriptors.json")).unwrap();
    let ours: Vec<serde_json::Value> = app_descriptors()
        .iter()
        .map(|d| serde_json::to_value(d.info()).unwrap())
        .collect();
    assert_eq!(serde_json::Value::Array(ours), pinned["app"]);
}

#[test]
fn bool_typo_is_refused() {
    let mut c = AppConfig::default();
    assert!((key("zetty-server").write)(&mut c, "ture", &test_context()).is_err());
    assert_eq!(c, AppConfig::default());
}

#[test]
fn bool_accepts_on_off_yes_no() {
    assert_eq!(
        (key("zetty-server").read)(&fresh("zetty-server", "on")),
        SettingValue::Bool(true)
    );
    assert_eq!(
        (key("check-updates").read)(&fresh("check-updates", "NO")),
        SettingValue::Bool(false)
    );
}

#[test]
fn choice_refusal_names_the_choices() {
    let mut c = AppConfig::default();
    let refusal = (key("appearance").write)(&mut c, "blue", &test_context()).unwrap_err();
    assert!(refusal.0.contains("system, dark, light"), "{refusal}");
}

#[test]
fn scheme_must_be_known() {
    let mut c = AppConfig::default();
    assert!((key("theme-dark").write)(&mut c, "Nope", &test_context()).is_err());
    assert_eq!(
        (key("theme-dark").read)(&fresh("theme-dark", "zetty dark")),
        SettingValue::String("Zetty Dark".into())
    );
}

#[test]
fn each_theme_takes_only_its_own_axis() {
    let mut c = AppConfig::default();
    assert!((key("theme-dark").write)(&mut c, "Zetty Light", &test_context()).is_err());
    assert!((key("theme-light").write)(&mut c, "Zetty Dark", &test_context()).is_err());
}

#[test]
fn duration_parses() {
    assert_eq!(
        (key("hibernate-after").read)(&fresh("hibernate-after", "15m")),
        SettingValue::Number(900.0)
    );
    let mut c = AppConfig::default();
    assert!((key("hibernate-after").write)(&mut c, "soon", &test_context()).is_err());
}

#[test]
fn ssh_hosts_refuse_an_unusable_entry() {
    let mut c = AppConfig::default();
    let refusal =
        (key("zetty-server-ssh-hosts").write)(&mut c, "a, -oProxyCommand=x", &test_context())
            .unwrap_err();
    assert!(refusal.0.contains("-oProxyCommand=x"));
    assert_eq!(
        (key("zetty-server-ssh-hosts").read)(&fresh("zetty-server-ssh-hosts", "a, me@b")),
        SettingValue::List(vec!["a".into(), "me@b".into()])
    );
}

#[test]
fn home_path_default_clears() {
    let set = fresh("zetty-home-path", "~/work");
    assert_eq!(
        (key("zetty-home-path").read)(&written("zetty-home-path", "default", set)),
        SettingValue::Null
    );
}

#[test]
fn reset_restores_the_default() {
    let mut c = fresh("zetty-server", "true");
    (key("zetty-server").reset)(&mut c);
    assert_eq!((key("zetty-server").read)(&c), key("zetty-server").default);
}

#[test]
fn values_display_plainly() {
    assert_eq!(SettingValue::Number(900.0).display(), "900");
    assert_eq!(SettingValue::Number(1.5).display(), "1.5");
    assert_eq!(
        SettingValue::List(vec!["a".into(), "b".into()]).display(),
        "a, b"
    );
    assert_eq!(SettingValue::Null.display(), "-");
}
