//! zettyd reads the settings for the agent features it runs itself
//! (`hibernate-after`, `zetty-hibernate-handoffs`, `preserve-sessions`)
//! from the user's config file, the one the app edits, and watches it.
//! It never writes or makes that file, and a pushed settings copy from an
//! older app changes nothing.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{Server, server_dir};
use zetty_proto::Msg;
use zettyd::client::Conn;

fn get(c: &mut Conn) -> (BTreeMap<String, String>, bool, bool) {
    match c.request(Msg::GetSettings).unwrap() {
        Msg::Settings {
            values,
            app,
            from_file,
        } => (values, app, from_file),
        other => panic!("{other:?}"),
    }
}

/// A config file holding `text`, somewhere of the test's own.
fn config_at(dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("cfg/zetty/config");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

fn hibernate_after(c: &mut Conn) -> Option<String> {
    get(c).0.get("hibernate-after").cloned()
}

#[test]
fn zettyd_reads_hibernate_after_from_the_config_file() {
    let dir = server_dir();
    let file = config_at(dir.path(), "hibernate-after = 2h\n");
    let s = Server::start_env(dir.path(), &[("ZETTY_CONFIG_FILE", file.to_str().unwrap())]);
    let (values, app, from_file) = get(&mut s.conn());
    assert_eq!(
        values.get("hibernate-after").map(String::as_str),
        Some("7200")
    );
    assert_eq!(
        values.get("zetty-hibernate-handoffs").map(String::as_str),
        Some("true")
    );
    assert_eq!(
        values.get("preserve-sessions").map(String::as_str),
        Some("true")
    );
    assert!(!app);
    assert!(from_file);
}

#[test]
fn an_edit_to_the_file_reaches_zettyd_within_two_seconds() {
    let dir = server_dir();
    let file = config_at(dir.path(), "hibernate-after = 2h\n");
    let s = Server::start_env(dir.path(), &[("ZETTY_CONFIG_FILE", file.to_str().unwrap())]);
    let mut c = s.conn();
    assert_eq!(hibernate_after(&mut c).as_deref(), Some("7200"));
    std::fs::write(&file, "hibernate-after = 30m\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while hibernate_after(&mut c).as_deref() != Some("1800") {
        assert!(
            Instant::now() < deadline,
            "still {:?}",
            hibernate_after(&mut c)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `ZETTY_CONFIG_FILE` wins over `$XDG_CONFIG_HOME` and `$HOME/.config`.
#[test]
fn zettyd_reads_the_config_file_it_is_pointed_at() {
    let dir = server_dir();
    let pointed = config_at(dir.path(), "hibernate-after = 2h\n");
    let xdg = dir.path().join("xdg");
    std::fs::create_dir_all(xdg.join("zetty")).unwrap();
    std::fs::write(xdg.join("zetty/config"), "hibernate-after = 5m\n").unwrap();
    let s = Server::start_env(
        dir.path(),
        &[
            ("ZETTY_CONFIG_FILE", pointed.to_str().unwrap()),
            ("XDG_CONFIG_HOME", xdg.to_str().unwrap()),
        ],
    );
    assert_eq!(hibernate_after(&mut s.conn()).as_deref(), Some("7200"));
    // With nothing pointed at, the XDG folder's file is the one.
    drop(s);
    let dir = server_dir();
    let s = Server::start_env(
        dir.path(),
        &[
            ("ZETTY_CONFIG_FILE", ""),
            ("XDG_CONFIG_HOME", xdg.to_str().unwrap()),
        ],
    );
    assert_eq!(hibernate_after(&mut s.conn()).as_deref(), Some("300"));
}

#[test]
fn no_config_file_means_every_default_and_none_is_written() {
    let dir = server_dir();
    let file = dir.path().join("cfg/zetty/config");
    let s = Server::start_env(dir.path(), &[("ZETTY_CONFIG_FILE", file.to_str().unwrap())]);
    let (values, _, from_file) = get(&mut s.conn());
    assert_eq!(
        values.get("hibernate-after").map(String::as_str),
        Some("off")
    );
    assert!(!from_file);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!file.exists(), "zettyd wrote the config file");
    assert!(
        !file.parent().unwrap().exists(),
        "zettyd made the config folder"
    );
}

/// An app of the previous release pushes its values at attach: answered
/// as before, and nothing changes.
#[test]
fn set_settings_from_an_old_app_changes_nothing() {
    let dir = server_dir();
    let file = config_at(dir.path(), "hibernate-after = 2h\n");
    let s = Server::start_env(dir.path(), &[("ZETTY_CONFIG_FILE", file.to_str().unwrap())]);
    let mut c = s.conn();
    let values = BTreeMap::from([("hibernate-after".to_owned(), "5".to_owned())]);
    assert!(matches!(
        c.request(Msg::SetSettings { values }).unwrap(),
        Msg::Edited { .. }
    ));
    assert_eq!(hibernate_after(&mut c).as_deref(), Some("7200"));
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "hibernate-after = 2h\n"
    );
}

/// The copy the previous release kept is neither read nor removed.
#[test]
fn the_old_settings_file_is_left_alone() {
    let dir = server_dir();
    let state = dir.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    // zettyd refuses a state folder others can write to: a umask of 002
    // (Ubuntu's) would leave this one group-writable.
    std::fs::set_permissions(&state, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let old = state.join("settings.json");
    std::fs::write(&old, r#"{"hibernate-after":"5"}"#).unwrap();
    let file = dir.path().join("cfg/zetty/config");
    let s = Server::start_env(dir.path(), &[("ZETTY_CONFIG_FILE", file.to_str().unwrap())]);
    assert_eq!(hibernate_after(&mut s.conn()).as_deref(), Some("off"));
    assert_eq!(
        std::fs::read_to_string(&old).unwrap(),
        r#"{"hibernate-after":"5"}"#
    );
}
