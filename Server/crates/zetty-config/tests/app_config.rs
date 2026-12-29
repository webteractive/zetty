//! Twins of the app's AppConfig tests (AppConfigTests, FileTreeConfigTests,
//! ForeignReservedKeyTests, SessionsViewModeTests, ViewerConfigTests, and
//! the config halves of BackgroundPane, AgentUsage, SessionPersistence,
//! ZmxMigrationCLI, SSHServerHost, KeyBindingConfiguration and
//! FileTreeBinding): each asserts what the Swift test asserts.

use zetty_config::app_config::{
    AppConfig, AppearanceMode, DEFAULT_FILE, FileTreeSettings, GhosttyDirective, KeyLine,
    RETIRED_RESERVED_KEYS, SessionsViewMode, SidebarPosition, is_reserved_but_unsupported,
    ssh_host_valid,
};

fn d(key: &str, value: &str) -> GhosttyDirective {
    GhosttyDirective {
        key: key.into(),
        value: value.into(),
    }
}

fn kl(key: &str, value: &str) -> KeyLine {
    KeyLine {
        key: key.into(),
        value: value.into(),
    }
}

fn p(text: &str) -> AppConfig {
    AppConfig::parse(text)
}

fn round(c: &AppConfig) -> AppConfig {
    AppConfig::parse(&c.render())
}

fn has_ghostty(c: &AppConfig, key: &str) -> bool {
    c.ghostty.iter().any(|g| g.key == key)
}

const DEFAULT_WIDTH: f64 = 220.0;

// AppConfigTests

#[test]
fn config_defaults_when_empty() {
    let c = p("");
    assert_eq!(c.appearance, AppearanceMode::System);
    assert_eq!(c.theme_dark, "Twilight");
    assert_eq!(c.theme_light, "Daylight");
}

#[test]
fn config_parses_all_keys() {
    let c = p("appearance = dark\ntheme-dark = Twilight\ntheme-light = Frost");
    assert_eq!(c.appearance, AppearanceMode::Dark);
    assert_eq!(c.theme_dark, "Twilight");
    assert_eq!(c.theme_light, "Frost");
}

#[test]
fn config_ignores_comments_and_blank_lines() {
    let c = p("# a comment\n  theme-dark = Ember\nappearance = light\n# trailing comment");
    assert_eq!(c.appearance, AppearanceMode::Light);
    assert_eq!(c.theme_dark, "Ember");
    assert_eq!(c.theme_light, "Daylight");
}

#[test]
fn config_forwards_pasted_ghostty_lines() {
    let c = p(
        "appearance = dark\ntheme-dark = Frost\nfont-family = JetBrains Mono\ncursor-style = bar\nbackground = #1e1e2e\nkeybind = ctrl+a=new_tab",
    );
    assert_eq!(c.appearance, AppearanceMode::Dark);
    assert_eq!(c.theme_dark, "Frost");
    assert_eq!(
        c.ghostty,
        vec![
            d("font-family", "JetBrains Mono"),
            d("cursor-style", "bar"),
            d("background", "#1e1e2e"),
            d("keybind", "ctrl+a=new_tab"),
        ]
    );
}

#[test]
fn config_ghostty_passthrough_round_trips() {
    let config = AppConfig {
        appearance: AppearanceMode::Dark,
        ghostty: vec![d("font-size", "14"), d("window-padding-x", "8")],
        ..AppConfig::default()
    };
    assert_eq!(round(&config), config);
}

#[test]
fn config_keys_are_case_insensitive_and_trimmed() {
    let c = p("  APPEARANCE  =  Dark  \n THEME-DARK = Nocturne ");
    assert_eq!(c.appearance, AppearanceMode::Dark);
    assert_eq!(c.theme_dark, "Nocturne");
}

#[test]
fn config_editor_is_reserved_not_passthrough() {
    let c = p("editor = Zed\nfont-size = 14");
    assert_eq!(c.editor.as_deref(), Some("Zed"));
    assert_eq!(c.ghostty, vec![d("font-size", "14")]);
    assert_eq!(p("").editor, None);
    assert_eq!(round(&c), c);
}

#[test]
fn config_bad_appearance_value_defaults() {
    let c = p("appearance = neon\ntheme-dark = Frost");
    assert_eq!(c.appearance, AppearanceMode::System);
    assert_eq!(c.theme_dark, "Frost");
    assert!(c.ghostty.is_empty());
}

#[test]
fn config_parses_sidebar_position() {
    assert_eq!(
        p("sidebar-position = right").sidebar_position,
        SidebarPosition::Right
    );
    assert_eq!(
        p("sidebar-position = LEFT").sidebar_position,
        SidebarPosition::Left
    );
    assert_eq!(p("").sidebar_position, SidebarPosition::Left);
    assert_eq!(
        p("sidebar-position = middle").sidebar_position,
        SidebarPosition::Left
    );
}

#[test]
fn config_renders_sidebar_position_round_trip() {
    let config = AppConfig {
        sidebar_position: SidebarPosition::Right,
        ..AppConfig::default()
    };
    assert_eq!(round(&config), config);
}

#[test]
fn ghostty_value_reads_last_wins() {
    let c = AppConfig {
        ghostty: vec![
            d("font-size", "12"),
            d("cursor-style", "bar"),
            d("font-size", "16"),
        ],
        ..AppConfig::default()
    };
    assert_eq!(c.ghostty_value("font-size"), Some("16"));
    assert_eq!(c.ghostty_value("cursor-style"), Some("bar"));
    assert_eq!(c.ghostty_value("font-family"), None);
}

#[test]
fn ghostty_value_matches_keys_case_insensitively() {
    let c = AppConfig {
        ghostty: vec![d("Font-Family", "Fira Code")],
        ..AppConfig::default()
    };
    assert_eq!(c.ghostty_value("font-family"), Some("Fira Code"));
    assert_eq!(c.ghostty_value("FONT-FAMILY"), Some("Fira Code"));
}

#[test]
fn setting_ghostty_appends_when_absent() {
    let c = AppConfig {
        ghostty: vec![d("cursor-style", "bar")],
        ..AppConfig::default()
    }
    .setting_ghostty("font-size", Some("15"));
    assert_eq!(
        c.ghostty,
        vec![d("cursor-style", "bar"), d("font-size", "15")]
    );
}

#[test]
fn setting_ghostty_replaces_last_in_place_and_collapses_duplicates() {
    let c = AppConfig {
        ghostty: vec![
            d("font-size", "12"),
            d("cursor-style", "bar"),
            d("font-size", "16"),
        ],
        ..AppConfig::default()
    }
    .setting_ghostty("font-size", Some("18"));
    assert_eq!(
        c.ghostty,
        vec![d("cursor-style", "bar"), d("font-size", "18")]
    );
}

#[test]
fn setting_ghostty_nil_removes_all_occurrences() {
    let c = AppConfig {
        ghostty: vec![
            d("font-size", "12"),
            d("cursor-style", "bar"),
            d("font-size", "16"),
        ],
        ..AppConfig::default()
    }
    .setting_ghostty("font-size", None);
    assert_eq!(c.ghostty, vec![d("cursor-style", "bar")]);
    assert_eq!(c.setting_ghostty("font-family", None).ghostty, c.ghostty);
}

#[test]
fn setting_ghostty_round_trips_through_render_and_parse() {
    let c = AppConfig::default()
        .setting_ghostty("font-family", Some("JetBrains Mono"))
        .setting_ghostty("font-size", Some("15"));
    let reparsed = round(&c);
    assert_eq!(
        reparsed.ghostty_value("font-family"),
        Some("JetBrains Mono")
    );
    assert_eq!(reparsed.ghostty_value("font-size"), Some("15"));
}

#[test]
fn config_parses_check_updates() {
    assert!(p("").check_updates);
    assert!(!p("check-updates = false").check_updates);
    assert!(p("check-updates = true").check_updates);
    assert!(
        !round(&AppConfig {
            check_updates: false,
            ..AppConfig::default()
        })
        .check_updates
    );
}

#[test]
fn config_parses_hibernate_after() {
    assert_eq!(p("").hibernate_after, 0.0);
    assert_eq!(p("hibernate-after = 60m").hibernate_after, 3600.0);
    assert_eq!(p("hibernate-after = 2h").hibernate_after, 7200.0);
    assert_eq!(p("hibernate-after = 90").hibernate_after, 90.0);
    assert_eq!(p("hibernate-after = off").hibernate_after, 0.0);
    assert_eq!(p("hibernate-after = garbage").hibernate_after, 0.0);
    assert_eq!(
        round(&AppConfig {
            hibernate_after: 3600.0,
            ..AppConfig::default()
        })
        .hibernate_after,
        3600.0
    );
}

#[test]
fn the_withdrawn_tiles_grid_key_is_still_not_forwarded_to_ghostty() {
    let config = p("zetty-tiles-grid = 3x3");
    assert!(!has_ghostty(&config, "zetty-tiles-grid"));
    assert!(is_reserved_but_unsupported("zetty-tiles-grid"));
    assert!(
        config
            .unsupported_keys
            .contains(&"zetty-tiles-grid".to_string())
    );
}

#[test]
fn the_withdrawn_tiles_grid_key_is_dropped_on_a_persist() {
    assert!(
        !p("zetty-tiles-grid = 3x3")
            .render()
            .contains("zetty-tiles-grid")
    );
}

#[test]
fn hibernate_handoffs_is_zettys_own_and_defaults_on() {
    assert!(p("").hibernate_handoffs);
    assert!(p("zetty-hibernate-handoffs = on").hibernate_handoffs);
    let off = p("zetty-hibernate-handoffs = false");
    assert!(!off.hibernate_handoffs);
    assert!(!has_ghostty(&off, "zetty-hibernate-handoffs"));
    assert!(!round(&off).hibernate_handoffs);
    assert!(round(&p("")).hibernate_handoffs);
}

#[test]
fn remote_machine_keys_are_zettys_own_and_default_off() {
    let empty = p("");
    assert!(!empty.serve_remote);
    assert!(!empty.show_remote_machines);
    let on = p("zetty-serve = on\nzetty-remote-machines = true");
    assert!(on.serve_remote);
    assert!(on.show_remote_machines);
    assert!(!on.ghostty.iter().any(|g| g.key.starts_with("zetty-")));
    let back = round(&on);
    assert!(back.serve_remote && back.show_remote_machines);
    assert!(!round(&empty).serve_remote);
}

#[test]
fn sidebar_hibernating_is_off_by_default_and_round_trips() {
    assert!(!p("").show_hibernating_in_sidebar);
    let on = p("zetty-sidebar-hibernating = true");
    assert!(on.show_hibernating_in_sidebar);
    assert!(on.unsupported_keys.is_empty());
    assert!(round(&on).show_hibernating_in_sidebar);
    assert!(!round(&p("")).show_hibernating_in_sidebar);
}

#[test]
fn preserve_sessions_defaults_on() {
    assert!(p("").preserve_sessions);
    assert!(AppConfig::default().preserve_sessions);
    assert!(!p("preserve-sessions = false").preserve_sessions);
    assert!(DEFAULT_FILE.contains("preserve-sessions = true"));
    assert!(!DEFAULT_FILE.contains("brew install"));
}

#[test]
fn zetty_server_defaults_off() {
    let empty = p("");
    assert!(!empty.server_enabled);
    assert!(empty.render().contains("zetty-server = false"));
    assert!(!round(&empty).server_enabled);
}

#[test]
fn zetty_server_parses() {
    let on = p("zetty-server = true");
    assert!(on.server_enabled);
    assert!(!has_ghostty(&on, "zetty-server"));
    assert!(round(&on).server_enabled);
}

// FileTreeConfigTests

#[test]
fn file_tree_defaults_show_everything_at_the_default_width() {
    let c = p("");
    assert!(c.file_tree.show_hidden);
    assert!(!c.file_tree.respect_gitignore);
    assert!(c.file_tree.extra_ignores.is_empty());
    assert_eq!(c.file_tree.width, DEFAULT_WIDTH);
    assert_eq!(FileTreeSettings::default().width, DEFAULT_WIDTH);
}

#[test]
fn file_tree_keys_parse() {
    let c = p(
        "zetty-file-tree-show-hidden = false\nzetty-file-tree-respect-gitignore = true\nzetty-file-tree-ignore = node_modules, .git , vendor\nzetty-file-tree-width = 320",
    );
    assert!(!c.file_tree.show_hidden);
    assert!(c.file_tree.respect_gitignore);
    assert_eq!(
        c.file_tree.extra_ignores,
        vec!["node_modules", ".git", "vendor"]
    );
    assert_eq!(c.file_tree.width, 320.0);
}

#[test]
fn file_tree_width_ignores_nonsense() {
    for v in ["wide", "-5", "0"] {
        assert_eq!(
            p(&format!("zetty-file-tree-width = {v}")).file_tree.width,
            DEFAULT_WIDTH,
            "{v}"
        );
    }
}

#[test]
fn file_tree_booleans_accept_the_usual_truthy_words() {
    for v in ["true", "yes", "on", "1"] {
        assert!(
            p(&format!("zetty-file-tree-respect-gitignore = {v}"))
                .file_tree
                .respect_gitignore
        );
    }
    assert!(
        !p("zetty-file-tree-respect-gitignore = nope")
            .file_tree
            .respect_gitignore
    );
}

#[test]
fn file_tree_keys_are_never_forwarded_to_ghostty() {
    let c = p(
        "zetty-file-tree-show-hidden = false\nzetty-file-tree-respect-gitignore = true\nzetty-file-tree-ignore = node_modules\nzetty-file-tree-width = 320",
    );
    assert!(c.ghostty.is_empty());
    assert!(c.unsupported_keys.is_empty());
}

#[test]
fn unknown_file_tree_key_is_swallowed_not_forwarded() {
    let c = p("zetty-file-tree-future-thing = true");
    assert!(c.ghostty.is_empty());
    assert_eq!(c.unsupported_keys, vec!["zetty-file-tree-future-thing"]);
}

#[test]
fn any_unknown_zetty_prefixed_key_is_swallowed() {
    let c = p("zetty-something-nobody-has-written-yet = 42");
    assert!(c.ghostty.is_empty());
    assert_eq!(
        c.unsupported_keys,
        vec!["zetty-something-nobody-has-written-yet"]
    );
}

#[test]
fn bare_file_tree_key_is_not_reserved() {
    let c = p("file-tree-show-hidden = false");
    assert!(c.unsupported_keys.is_empty());
    assert_eq!(c.ghostty.len(), 1);
}

#[test]
fn file_tree_keys_survive_a_render_round_trip() {
    let original = p(
        "zetty-file-tree-show-hidden = false\nzetty-file-tree-respect-gitignore = true\nzetty-file-tree-ignore = node_modules, vendor\nzetty-file-tree-width = 320",
    );
    assert_eq!(round(&original).file_tree, original.file_tree);
}

#[test]
fn rendered_defaults_also_round_trip() {
    let original = p("");
    assert_eq!(round(&original).file_tree, original.file_tree);
}

// ForeignReservedKeyTests

#[test]
fn unknown_notify_key_is_not_forwarded_to_ghostty() {
    let c = p("notify-poke   = false");
    assert!(c.ghostty.is_empty());
    assert_eq!(c.unsupported_keys, vec!["notify-poke"]);
}

#[test]
fn unknown_notify_keys_are_swallowed_but_real_ones_still_parse() {
    let c = p("notify-sound = false\nnotify-future-thing = true");
    assert!(!c.notify_sound);
    assert!(c.ghostty.is_empty());
    assert_eq!(c.unsupported_keys, vec!["notify-future-thing"]);
}

#[test]
fn retired_zetty_keys_are_reserved() {
    for key in RETIRED_RESERVED_KEYS {
        assert!(
            p(&format!("{key} = whatever")).ghostty.is_empty(),
            "{key} leaked"
        );
    }
}

#[test]
fn confirm_quit_is_retired_and_dropped_on_render() {
    let c = p("confirm-quit = false\nfont-size = 14");
    assert_eq!(c.ghostty.len(), 1);
    assert_eq!(c.unsupported_keys, vec!["confirm-quit"]);
    assert!(!c.render().contains("confirm-quit"));
}

#[test]
fn real_ghostty_directives_still_pass_through() {
    let c = p("font-family = Andale Mono\nfont-size = 14\ncursor-style = bar");
    assert_eq!(c.ghostty.len(), 3);
    assert!(c.unsupported_keys.is_empty());
    assert_eq!(c.ghostty_value("font-family"), Some("Andale Mono"));
}

#[test]
fn unsupported_keys_are_dropped_on_render() {
    let rendered = p("notify-poke = false\nfont-size = 14").render();
    assert!(!rendered.contains("notify-poke"));
    assert_eq!(
        AppConfig::parse(&rendered).ghostty_value("font-size"),
        Some("14")
    );
}

// SessionsViewModeTests

#[test]
fn sessions_view_defaults_to_the_drawer() {
    assert_eq!(p("").sessions_view, SessionsViewMode::Drawer);
}

#[test]
fn sessions_view_parses_both_forms() {
    assert_eq!(
        p("zetty-sessions-view = window").sessions_view,
        SessionsViewMode::Window
    );
    assert_eq!(
        p("zetty-sessions-view = drawer").sessions_view,
        SessionsViewMode::Drawer
    );
    assert_eq!(
        p("zetty-sessions-view = WINDOW").sessions_view,
        SessionsViewMode::Window
    );
}

#[test]
fn an_unknown_value_keeps_the_default_rather_than_breaking_the_config() {
    assert_eq!(
        p("zetty-sessions-view = sideways").sessions_view,
        SessionsViewMode::Drawer
    );
}

#[test]
fn the_setting_round_trips_through_rendered() {
    let mut c = p("");
    c.sessions_view = SessionsViewMode::Window;
    assert_eq!(round(&c).sessions_view, SessionsViewMode::Window);
    c.sessions_view = SessionsViewMode::Drawer;
    assert_eq!(round(&c).sessions_view, SessionsViewMode::Drawer);
}

#[test]
fn the_key_never_reaches_ghostty() {
    assert!(
        p("zetty-sessions-view = window")
            .render()
            .contains("zetty-sessions-view")
    );
    assert!(!has_ghostty(
        &p("zetty-sessions-view = window"),
        "zetty-sessions-view"
    ));
}

#[test]
fn tile_manager_view_is_its_own_setting_defaulting_to_the_drawer() {
    assert_eq!(p("").tile_manager_view, SessionsViewMode::Drawer);
    assert_eq!(
        p("zetty-sessions-view = window").tile_manager_view,
        SessionsViewMode::Drawer
    );
    assert_eq!(
        p("zetty-tile-manager-view = Window").tile_manager_view,
        SessionsViewMode::Window
    );
    assert_eq!(
        p("zetty-tile-manager-view = sideways").tile_manager_view,
        SessionsViewMode::Drawer
    );
}

#[test]
fn tile_manager_view_round_trips_and_never_reaches_ghostty() {
    let c = AppConfig {
        tile_manager_view: SessionsViewMode::Window,
        ..p("")
    };
    let back = round(&c);
    assert_eq!(back.tile_manager_view, SessionsViewMode::Window);
    assert!(!has_ghostty(&back, "zetty-tile-manager-view"));
}

// ViewerConfigTests

#[test]
fn viewer_keys_have_defaults() {
    let c = AppConfig::default();
    assert_eq!(
        c.viewer_highlight_command,
        "bat --style=plain --color=always --paging=never"
    );
    assert_eq!(c.viewer_max_bytes, 2_097_152);
}

#[test]
fn viewer_keys_parse() {
    let c = p("viewer-highlight-command = highlight -O ansi\nviewer-max-bytes = 4096");
    assert_eq!(c.viewer_highlight_command, "highlight -O ansi");
    assert_eq!(c.viewer_max_bytes, 4096);
}

#[test]
fn viewer_highlight_can_be_disabled() {
    for v in ["off", "none", "false"] {
        assert!(
            p(&format!("viewer-highlight-command = {v}"))
                .viewer_highlight_command
                .is_empty()
        );
    }
}

#[test]
fn viewer_max_bytes_ignores_nonsense() {
    assert_eq!(p("viewer-max-bytes = banana").viewer_max_bytes, 2_097_152);
    assert_eq!(p("viewer-max-bytes = -5").viewer_max_bytes, 2_097_152);
}

#[test]
fn viewer_keys_never_reach_ghostty() {
    let c = p("viewer-highlight-command = bat --color=always\nviewer-max-bytes = 4096");
    assert!(c.ghostty.is_empty());
    assert!(c.unsupported_keys.is_empty());
}

#[test]
fn viewer_keys_survive_a_render_reparse_round_trip() {
    let c = AppConfig {
        viewer_highlight_command: "highlight -O ansi".into(),
        viewer_max_bytes: 4096,
        ..AppConfig::default()
    };
    let back = round(&c);
    assert_eq!(back.viewer_highlight_command, "highlight -O ansi");
    assert_eq!(back.viewer_max_bytes, 4096);
    assert!(back.ghostty.is_empty());
}

#[test]
fn disabled_highlight_survives_a_round_trip() {
    let back = round(&AppConfig {
        viewer_highlight_command: String::new(),
        ..AppConfig::default()
    });
    assert!(back.viewer_highlight_command.is_empty());
    assert!(back.ghostty.is_empty());
}

// BackgroundPaneConfigTests

#[test]
fn free_background_panes_after_parses_durations() {
    assert_eq!(
        p("free-background-panes-after = 90").free_background_panes_after,
        90.0
    );
    assert_eq!(
        p("free-background-panes-after = 5m").free_background_panes_after,
        300.0
    );
    assert_eq!(
        p("free-background-panes-after = 2h").free_background_panes_after,
        7200.0
    );
}

#[test]
fn free_background_panes_after_defaults_to_off() {
    assert_eq!(AppConfig::default().free_background_panes_after, 0.0);
    assert_eq!(
        p("free-background-panes-after = off").free_background_panes_after,
        0.0
    );
    assert_eq!(
        p("free-background-panes-after = garbage").free_background_panes_after,
        0.0
    );
}

#[test]
fn free_background_panes_key_never_reaches_ghostty() {
    let c = p("free-background-panes-after = 5m");
    assert!(c.ghostty.is_empty());
    assert!(c.unsupported_keys.is_empty());
}

#[test]
fn free_background_panes_survives_a_render_reparse_round_trip() {
    let back = round(&AppConfig {
        free_background_panes_after: 600.0,
        ..AppConfig::default()
    });
    assert_eq!(back.free_background_panes_after, 600.0);
    assert!(back.ghostty.is_empty());
}

#[test]
fn off_survives_a_render_reparse_round_trip() {
    let back = round(&AppConfig::default());
    assert_eq!(back.free_background_panes_after, 0.0);
    assert!(back.ghostty.is_empty());
}

// AgentUsageTests

#[test]
fn claude_mod_key_is_zettys_own_and_defaults_on() {
    assert!(p("").claude_mod);
    let off = p("zetty-claude-mod = false");
    assert!(!off.claude_mod);
    assert!(!has_ghostty(&off, "zetty-claude-mod"));
    assert!(
        !off.unsupported_keys
            .contains(&"zetty-claude-mod".to_string())
    );
    assert!(!round(&off).claude_mod);
}

#[test]
fn claude_tools_key_is_zettys_own_and_defaults_on() {
    assert!(p("").claude_tools);
    let off = p("zetty-claude-tools = false");
    assert!(!off.claude_tools);
    assert!(off.claude_mod);
    assert!(!has_ghostty(&off, "zetty-claude-tools"));
    assert!(!round(&off).claude_tools);
}

// SessionPersistenceTests

#[test]
fn config_parses_notification_keys() {
    assert!(!p("notify-sound = false").notify_sound);
    assert!(!p("notify-badge = false").notify_badge);
    assert!(!p("notify-system = false").notify_system);
    assert!(p("").notify_sound && p("").notify_badge && p("").notify_system);
    assert!(
        p("notify-sound = false\nnotify-badge = false\nnotify-system = false")
            .ghostty
            .is_empty()
    );
    let c = AppConfig {
        notify_sound: false,
        notify_badge: false,
        notify_system: false,
        ..AppConfig::default()
    };
    assert_eq!(round(&c), c);
}

#[test]
fn config_parses_preserve_sessions() {
    assert!(p("preserve-sessions = true").preserve_sessions);
    assert!(!p("preserve-sessions = false").preserve_sessions);
    assert!(p("").preserve_sessions);
    assert!(p("preserve-sessions = true").ghostty.is_empty());
    let c = AppConfig {
        preserve_sessions: true,
        ..AppConfig::default()
    };
    assert_eq!(round(&c), c);
}

#[test]
fn config_parses_restore_scrollback() {
    assert!(!p("restore-scrollback = false").restore_scrollback);
    assert!(p("restore-scrollback = true").restore_scrollback);
    assert!(p("").restore_scrollback);
    assert!(p("restore-scrollback = false").ghostty.is_empty());
    let c = AppConfig {
        restore_scrollback: false,
        ..AppConfig::default()
    };
    assert_eq!(round(&c), c);
}

#[test]
fn config_parses_restart_recovery() {
    assert!(p("").restart_recovery);
    assert!(!p("zetty-restart-recovery = false").restart_recovery);
    assert!(!p("zetty-restart-recovery = off").restart_recovery);
    assert!(
        AppConfig {
            restart_recovery: false,
            ..AppConfig::default()
        }
        .render()
        .contains("zetty-restart-recovery = false")
    );
    assert!(p("zetty-restart-recovery = true").ghostty.is_empty());
}

// ZmxMigrationCLITests

#[test]
fn auto_migrate_defaults_on_and_round_trips() {
    assert!(p("").zmx_auto_migrate);
    assert!(!p("zetty-zmx-auto-migrate = false").zmx_auto_migrate);
    assert!(!p("zetty-zmx-auto-migrate = off").zmx_auto_migrate);
    assert!(
        AppConfig {
            zmx_auto_migrate: false,
            ..AppConfig::default()
        }
        .render()
        .contains("zetty-zmx-auto-migrate = false")
    );
    assert!(
        AppConfig::default()
            .render()
            .contains("zetty-zmx-auto-migrate = true")
    );
    assert!(p("zetty-zmx-auto-migrate = true").ghostty.is_empty());
}

// SSHServerHostTests

#[test]
fn ssh_hosts_round_trip_through_the_config() {
    let c = p("zetty-server-ssh-hosts = box, me@vm.local\n");
    assert_eq!(c.server_ssh_hosts, vec!["box", "me@vm.local"]);
    assert!(
        c.render()
            .contains("zetty-server-ssh-hosts = box, me@vm.local")
    );
    assert_eq!(round(&c), c);
    assert!(p("").server_ssh_hosts.is_empty());
}

#[test]
fn unusable_ssh_hosts_are_dropped() {
    let c = p("zetty-server-ssh-hosts = -oProxyCommand=x, a b, box, box ,ok_1, $(id)\n");
    assert_eq!(c.server_ssh_hosts, vec!["box", "ok_1"]);
}

#[test]
fn an_ssh_host_is_a_name_or_user_at_name() {
    for good in ["box", "me@box", "web1.example.com", "a-b_c.d", "_x"] {
        assert!(ssh_host_valid(good), "{good}");
    }
    let long = "a".repeat(256);
    for bad in [
        "",
        "-x",
        "@box",
        ".box",
        "a b",
        "box;id",
        "a/b",
        "box:22",
        "ssh://box",
        "\u{e9}",
        "a\nb",
        &long,
    ] {
        assert!(!ssh_host_valid(bad), "{bad}");
    }
}

// KeyBindingConfigurationTests: the key layer itself stays Swift (C5); the
// core keeps its lines.

#[test]
fn keybindings_rendered_preserves_custom_binding_lines() {
    let c = p("prefix = ctrl+a\nbind = s split-vertical\ncopy-bind = n copy-cursor-down");
    assert_eq!(
        round(&c).key_lines,
        vec![
            kl("prefix", "ctrl+a"),
            kl("bind", "s split-vertical"),
            kl("copy-bind", "n copy-cursor-down")
        ]
    );
}

#[test]
fn keybindings_ghostty_keybind_still_forwards() {
    let c = p("prefix = ctrl+a\nkeybind = ctrl+d=new_split:right\nbind = s split-vertical");
    assert_eq!(c.key_lines[0], kl("prefix", "ctrl+a"));
    assert_eq!(c.ghostty, vec![d("keybind", "ctrl+d=new_split:right")]);
}

#[test]
fn keybindings_tmux_passthrough_defaults_on() {
    assert!(p("").tmux_passthrough);
    assert!(p(DEFAULT_FILE).tmux_passthrough);
}

#[test]
fn keybindings_tmux_passthrough_can_be_disabled_and_survives_render() {
    let c = p("zetty-tmux-passthrough = false");
    assert!(!c.tmux_passthrough);
    assert!(c.unsupported_keys.is_empty());
    assert!(c.ghostty.is_empty());
    assert!(!round(&c).tmux_passthrough);
}

// FileTreeBindingTests (the Swift half binds toggle-file-tree)

#[test]
fn rebound_toggle_survives_a_render_round_trip() {
    assert_eq!(
        round(&p("bind = f toggle-file-tree")).key_lines,
        vec![kl("bind", "f toggle-file-tree")]
    );
}
