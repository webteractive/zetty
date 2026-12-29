//! Twins of the app's HomePathTests (the config half; the workspace half
//! stays Swift).

use zetty_config::app_config::AppConfig;

fn with_home(path: &str) -> AppConfig {
    AppConfig {
        home_path: Some(path.into()),
        ..AppConfig::default()
    }
}

#[test]
fn home_path_defaults_to_unset() {
    assert_eq!(AppConfig::parse("").home_path, None);
}

#[test]
fn home_path_parses() {
    assert_eq!(
        AppConfig::parse("zetty-home-path = /Users/x/Projects")
            .home_path
            .as_deref(),
        Some("/Users/x/Projects")
    );
}

#[test]
fn home_path_words_meaning_default_clear_the_override() {
    for v in ["off", "none", "default", "~"] {
        assert_eq!(
            AppConfig::parse(&format!("zetty-home-path = {v}")).home_path,
            None,
            "{v}"
        );
    }
}

#[test]
fn home_path_is_never_forwarded_to_ghostty() {
    let c = AppConfig::parse("zetty-home-path = /Users/x/Projects");
    assert!(c.ghostty.is_empty());
    assert!(c.unsupported_keys.is_empty());
}

#[test]
fn home_path_survives_a_runtime_persist() {
    let c = AppConfig::parse("zetty-home-path = /Users/x/Projects");
    assert_eq!(
        AppConfig::parse(&c.render()).home_path.as_deref(),
        Some("/Users/x/Projects")
    );
}

#[test]
fn rendered_omits_an_unset_home_path() {
    assert_eq!(
        AppConfig::parse(&AppConfig::default().render()).home_path,
        None
    );
}

#[test]
fn resolved_home_path_falls_back_to_the_real_home() {
    assert_eq!(
        AppConfig::default().resolved_home_path("/Users/x"),
        "/Users/x"
    );
}

#[test]
fn resolved_home_path_expands_leading_tilde() {
    assert_eq!(
        with_home("~/Projects").resolved_home_path("/Users/x"),
        "/Users/x/Projects"
    );
}

#[test]
fn resolved_home_path_leaves_an_interior_or_bare_tilde_alone() {
    assert_eq!(
        with_home("/srv/~backup").resolved_home_path("/Users/x"),
        "/srv/~backup"
    );
    assert_eq!(
        with_home("~backup").resolved_home_path("/Users/x"),
        "~backup"
    );
}

#[test]
fn resolved_home_path_strips_a_trailing_slash() {
    assert_eq!(
        with_home("/Users/x/Projects/").resolved_home_path("/Users/x"),
        "/Users/x/Projects"
    );
    assert_eq!(with_home("/").resolved_home_path("/Users/x"), "/");
}

#[test]
fn home_path_value_abbreviates_inside_home() {
    assert_eq!(
        AppConfig::home_path_value("/Users/x/Projects", "/Users/x").as_deref(),
        Some("~/Projects")
    );
}

#[test]
fn home_path_value_keeps_a_path_outside_home_absolute() {
    assert_eq!(
        AppConfig::home_path_value("/Volumes/work", "/Users/x").as_deref(),
        Some("/Volumes/work")
    );
    assert_eq!(
        AppConfig::home_path_value("/Users/xavier", "/Users/x").as_deref(),
        Some("/Users/xavier")
    );
}

#[test]
fn home_path_value_clears_when_picking_the_home_directory() {
    assert_eq!(AppConfig::home_path_value("/Users/x", "/Users/x"), None);
    assert_eq!(AppConfig::home_path_value("/Users/x/", "/Users/x"), None);
    assert_eq!(AppConfig::home_path_value("  ", "/Users/x"), None);
}

#[test]
fn home_path_value_round_trips_through_the_resolver() {
    for picked in ["/Users/x/Projects", "/Volumes/work", "/Users/x"] {
        let c = AppConfig {
            home_path: AppConfig::home_path_value(picked, "/Users/x"),
            ..AppConfig::default()
        };
        assert_eq!(c.resolved_home_path("/Users/x"), picked);
    }
}
