//! Twins of the app's AppConfigEditorTests and the Ghostty half of
//! SettingsEditingTests, the edits Swift pinned, and the two-phase checks
//! (C6).

mod common;

use common::{fixture, test_context};
use zetty_config::app_config::{AppConfig, GhosttyDirective, KeyLine};
use zetty_config::app_editor::{Planned, plan, report, setting_ghostty_directives};
use zetty_config::descriptors::{Context, app_descriptors};
use zetty_config::report::{Action, ConfigCommand};
use zetty_config::value::SettingValue;

fn cmd(action: Action, key: Option<&str>, value: Option<&str>, add: bool) -> ConfigCommand {
    ConfigCommand {
        action,
        key: key.map(str::to_owned),
        value: value.map(str::to_owned),
        add,
        all: false,
        project: None,
    }
}

fn set(key: &str, value: &str) -> ConfigCommand {
    cmd(Action::Set, Some(key), Some(value), false)
}

fn add(key: &str, value: &str) -> ConfigCommand {
    cmd(Action::Set, Some(key), Some(value), true)
}

fn unset(key: &str) -> ConfigCommand {
    cmd(Action::Unset, Some(key), None, false)
}

fn apply(c: &ConfigCommand, to: &AppConfig) -> Planned {
    plan(c, to, &test_context()).unwrap_or_else(|e| panic!("{e}"))
}

fn refusal(c: &ConfigCommand, to: &AppConfig) -> Option<String> {
    plan(c, to, &test_context()).err().map(|e| e.0)
}

fn d(key: &str, value: &str) -> GhosttyDirective {
    GhosttyDirective {
        key: key.into(),
        value: value.into(),
    }
}

fn keybinds() -> AppConfig {
    AppConfig::parse("keybind = a=b\nfont-size = 13\nkeybind = c=d\n")
}

fn values(c: &AppConfig, key: &str) -> Vec<String> {
    c.ghostty
        .iter()
        .filter(|g| g.key == key)
        .map(|g| g.value.clone())
        .collect()
}

// AppConfigEditorTests

#[test]
fn set_writes_and_says_so() {
    let r = apply(&set("zetty-server", "true"), &AppConfig::default());
    assert!(r.config.server_enabled);
    assert_eq!(r.message, "zetty-server = true");
    assert!(r.checks.ghostty.is_none());
}

#[test]
fn set_to_the_same_value_says_already() {
    assert_eq!(
        apply(&set("zetty-server", "false"), &AppConfig::default()).message,
        "zetty-server is already false"
    );
}

#[test]
fn unknown_bare_key_points_at_ghostty() {
    assert!(
        refusal(&set("font-size", "14"), &AppConfig::default())
            .unwrap()
            .contains("not a Zetty setting (Ghostty settings are ghostty.font-size)")
    );
}

#[test]
fn ghostty_set_replaces_every_line() {
    let r = apply(&set("ghostty.keybind", "x=y"), &keybinds());
    assert_eq!(values(&r.config, "keybind"), vec!["x=y"]);
    assert!(r.config.ghostty.contains(&d("font-size", "13")));
    assert!(r.checks.ghostty.is_some());
}

#[test]
fn ghostty_add_appends() {
    let r = apply(&add("ghostty.keybind", "x=y"), &keybinds());
    assert_eq!(values(&r.config, "keybind"), vec!["a=b", "c=d", "x=y"]);
}

#[test]
fn ghostty_unset_removes_them() {
    let r = apply(&unset("ghostty.keybind"), &keybinds());
    assert_eq!(r.config.ghostty, vec![d("font-size", "13")]);
    assert!(r.checks.ghostty.is_some());
}

#[test]
fn ghostty_key_that_is_zettys_is_refused() {
    assert!(refusal(&set("ghostty.zetty-server", "true"), &AppConfig::default()).is_some());
}

#[test]
fn bind_add_keeps_the_others() {
    let first = apply(&set("bind", "x close-pane"), &AppConfig::default()).config;
    let both = apply(&add("bind", "y split-vertical"), &first).config;
    let binds: Vec<&str> = both
        .key_lines
        .iter()
        .filter(|l| l.key == "bind")
        .map(|l| l.value.as_str())
        .collect();
    assert_eq!(binds, vec!["x close-pane", "y split-vertical"]);
}

#[test]
fn add_on_a_single_value_key_is_refused() {
    assert_eq!(
        refusal(&add("zetty-server", "true"), &AppConfig::default()).as_deref(),
        Some("--add is for bind, copy-bind and ghostty.<key>")
    );
}

#[test]
fn reserved_but_unsupported_key_is_refused_by_set() {
    assert!(
        refusal(&set("zetty-not-a-key", "1"), &AppConfig::default())
            .unwrap()
            .contains("zetty-not-a-key")
    );
}

#[test]
fn list_shows_only_changed_unless_all() {
    assert!(
        report(&AppConfig::default(), false, None)
            .unwrap()
            .settings
            .is_empty()
    );
    let changed = apply(&set("zetty-server", "true"), &AppConfig::default()).config;
    let keys: Vec<String> = report(&changed, false, None)
        .unwrap()
        .settings
        .into_iter()
        .map(|e| e.key)
        .collect();
    assert_eq!(keys, vec!["zetty-server"]);
    let everything: Vec<String> = report(&keybinds(), true, None)
        .unwrap()
        .settings
        .into_iter()
        .map(|e| e.key)
        .collect();
    assert_eq!(everything.len(), app_descriptors().len() + 2);
    assert_eq!(
        everything[everything.len() - 2..],
        ["ghostty.keybind", "ghostty.font-size"]
    );
}

#[test]
fn get_unknown_key_is_refused() {
    assert!(report(&AppConfig::default(), false, Some("nope")).is_err());
}

#[test]
fn get_ghostty_key_lists_its_lines() {
    let entries = report(&keybinds(), false, Some("ghostty.keybind"))
        .unwrap()
        .settings;
    let got: Vec<SettingValue> = entries.into_iter().map(|e| e.value).collect();
    assert_eq!(
        got,
        vec![SettingValue::List(vec!["a=b".into(), "c=d".into()])]
    );
}

#[test]
fn effective_equals_value_at_app_scope() {
    let r = report(&AppConfig::default(), true, None).unwrap();
    assert_eq!(r.scope, "app");
    assert!(r.settings.iter().all(|e| e.effective == e.value));
}

#[test]
fn unset_puts_the_default_back() {
    let on = apply(&set("zetty-server", "true"), &AppConfig::default()).config;
    let r = apply(&unset("zetty-server"), &on);
    assert!(!r.config.server_enabled);
    assert_eq!(r.message, "zetty-server = false (the default)");
}

#[test]
fn command_decodes_without_add_or_all() {
    let c: ConfigCommand = serde_json::from_str(r#"{"action":"list"}"#).unwrap();
    assert_eq!(c, cmd(Action::List, None, None, false));
}

#[test]
fn a_line_break_in_any_value_is_refused() {
    for (key, value) in [
        ("zetty-file-tree-ignore", "node_modules\nfont-size = banana"),
        ("editor", "code\r\n--wait"),
        ("ghostty.font-family", "Menlo\r\nfont-size = banana"),
        ("bind", "x close-pane\u{2028}y split-vertical"),
    ] {
        assert_eq!(
            refusal(&set(key, value), &AppConfig::default()),
            Some(format!("{key}: a value is one line")),
            "{key}"
        );
    }
}

#[test]
fn durations_take_hours_and_off() {
    assert_eq!(
        apply(&set("hibernate-after", "2h"), &AppConfig::default())
            .config
            .hibernate_after,
        7200.0
    );
    let on = apply(&set("hibernate-after", "60m"), &AppConfig::default()).config;
    assert_eq!(
        apply(&set("hibernate-after", "off"), &on)
            .config
            .hibernate_after,
        0.0
    );
}

#[test]
fn a_value_the_file_cannot_hold_is_refused() {
    assert_eq!(
        refusal(&set("hibernate-after", "0.5"), &AppConfig::default()).as_deref(),
        Some("hibernate-after: \"0.5\" would be saved as 0")
    );
    assert_eq!(
        refusal(&set("zetty-file-tree-width", "0.4"), &AppConfig::default()).as_deref(),
        Some("zetty-file-tree-width: \"0.4\" would be saved as 220")
    );
}

#[test]
fn unset_removes_a_retired_key() {
    let config = AppConfig::parse("zetty-retired-thing = 1\n");
    assert_eq!(config.unsupported_keys, vec!["zetty-retired-thing"]);
    let r = apply(&unset("zetty-retired-thing"), &config);
    assert!(r.config.unsupported_keys.is_empty());
    assert_eq!(r.message, "zetty-retired-thing removed");
    assert_eq!(
        refusal(&unset("zetty-retired-thing"), &AppConfig::default()).as_deref(),
        Some("zetty-retired-thing is not set")
    );
}

// SettingsEditingTests (the Ghostty half)

#[test]
fn ghostty_editor_lists_directives_in_order() {
    let c = AppConfig::parse("font-size = 14\nkeybind = a=b\nkeybind = c=d");
    assert_eq!(
        c.ghostty_text(),
        "font-size = 14\nkeybind = a=b\nkeybind = c=d"
    );
}

#[test]
fn setting_ghostty_directives_replaces_the_block() {
    let (c, issues) = setting_ghostty_directives(
        &AppConfig::parse("font-size = 14"),
        "cursor-style = bar\n\n# note\nkeybind = a=b",
    );
    assert!(issues.is_empty());
    assert_eq!(
        c.ghostty,
        vec![d("cursor-style", "bar"), d("keybind", "a=b")]
    );
}

#[test]
fn setting_ghostty_directives_rejects_zetty_keys() {
    let (c, issues) = setting_ghostty_directives(
        &AppConfig::default(),
        "appearance = dark\nzetty-file-tree-width = 300\nbind = s split-vertical\ncursor-style = bar",
    );
    assert_eq!(issues.len(), 3);
    assert_eq!(c.ghostty, vec![d("cursor-style", "bar")]);
    assert_eq!(c.appearance, AppConfig::default().appearance);
}

#[test]
fn setting_ghostty_directives_rejects_malformed_lines() {
    let (c, issues) =
        setting_ghostty_directives(&AppConfig::default(), "cursor-style\n= bar\nfont-size =");
    assert_eq!(issues.len(), 3);
    assert!(c.ghostty.is_empty());
}

#[test]
fn setting_ghostty_directives_keeps_color_values() {
    let (c, _) = setting_ghostty_directives(&AppConfig::default(), "background = #101010");
    assert_eq!(c.ghostty, vec![d("background", "#101010")]);
}

// C6: what only the app can check.

#[test]
fn a_ghostty_change_is_handed_to_the_ghostty_check() {
    let r = apply(&set("ghostty.font-size", "14"), &keybinds());
    assert_eq!(r.checks.ghostty.as_ref(), Some(&r.config.ghostty));
    assert!(r.config.ghostty.contains(&d("font-size", "14")));
    assert!(r.checks.key_lines.is_none());
}

#[test]
fn a_bind_change_is_handed_to_the_key_check() {
    // Swift refused this itself; the core hands it to the app's key check.
    let r = apply(&set("bind", "nonsense"), &AppConfig::default());
    assert_eq!(
        r.checks.key_lines,
        Some(vec![KeyLine {
            key: "bind".into(),
            value: "nonsense".into()
        }])
    );
    assert!(r.checks.ghostty.is_none());
    let unchanged = apply(&set("zetty-server", "true"), &AppConfig::default());
    assert_eq!(unchanged.checks, Default::default());
}

#[test]
fn app_only_keys_are_refused_without_the_app() {
    let none = Context::default();
    for (key, value) in [
        ("theme-dark", "Midnight"),
        ("ghostty.x", "1"),
        ("bind", "s split-vertical"),
    ] {
        assert_eq!(
            plan(&set(key, value), &AppConfig::default(), &none)
                .unwrap_err()
                .0,
            format!("{key} needs the Zetty app to check it")
        );
    }
    // Nothing to check: the default comes back, a line goes.
    assert!(plan(&unset("theme-dark"), &AppConfig::default(), &none).is_ok());
    assert!(plan(&unset("ghostty.keybind"), &keybinds(), &none).is_ok());
    assert!(plan(&set("zetty-server", "true"), &AppConfig::default(), &none).is_ok());
}

/// Every edit Swift pinned. Two Swift refusals came from its key layer,
/// which stays Swift (C5): the core hands those lines to the app's check
/// instead, and the app refuses them there.
#[test]
fn edits_match_the_swift_fixtures() {
    let mut deferred = Vec::new();
    for line in fixture("edits.jsonl").lines() {
        let row: serde_json::Value = serde_json::from_str(line).unwrap();
        let case = &row["case"];
        let name = case["name"].as_str().unwrap();
        let command: ConfigCommand = serde_json::from_value(case["command"].clone()).unwrap();
        let config = AppConfig::parse(case["file"].as_str().unwrap());
        let want = &row["result"];
        if matches!(command.action, Action::List | Action::Get) {
            let got = report(&config, command.all, command.key.as_deref());
            match (got, want.get("report"), want.get("refusal")) {
                (Ok(r), Some(pinned), _) => {
                    assert_eq!(&serde_json::to_value(&r).unwrap(), pinned, "{name}")
                }
                (Err(e), _, Some(pinned)) => assert_eq!(e.0, pinned.as_str().unwrap(), "{name}"),
                (got, ..) => panic!("{name}: got {got:?}, want {want}"),
            }
            continue;
        }
        match (
            plan(&command, &config, &test_context()),
            want.get("refusal"),
        ) {
            (Err(e), Some(pinned)) => assert_eq!(e.0, pinned.as_str().unwrap(), "{name}"),
            (Ok(p), Some(_)) if p.checks.key_lines.is_some() => deferred.push(name.to_owned()),
            (Ok(p), None) => {
                assert_eq!(p.message, want["message"].as_str().unwrap(), "{name}");
                assert_eq!(
                    p.config.render(),
                    want["rendered"].as_str().unwrap(),
                    "{name}"
                );
                assert_eq!(
                    p.checks.ghostty.is_some(),
                    want["ghosttyChanged"].as_bool().unwrap(),
                    "{name}"
                );
                assert_eq!(
                    serde_json::to_value(&p.config.unsupported_keys).unwrap(),
                    want["unsupported"],
                    "{name}"
                );
            }
            (got, _) => panic!("{name}: got {got:?}, want {want}"),
        }
    }
    deferred.sort();
    assert_eq!(
        deferred,
        vec!["bind-nonsense", "prefix-bad"],
        "the key layer's refusals"
    );
}
