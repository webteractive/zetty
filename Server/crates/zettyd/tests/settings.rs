//! The settings zettyd keeps for the agent features it runs itself
//! (`hibernate-after`, `zetty-hibernate-handoffs`, `preserve-sessions`):
//! pushed by an attached app, or set by `zetty-rs config` without one.

mod common;

use std::collections::BTreeMap;

use common::{Server, server_dir};
use zetty_proto::{ErrorCode, Msg};
use zettyd::client::Conn;

fn set(c: &mut Conn, pairs: &[(&str, &str)]) -> Msg {
    let values: BTreeMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    c.request(Msg::SetSettings { values }).unwrap()
}

fn get(c: &mut Conn) -> (BTreeMap<String, String>, bool) {
    match c.request(Msg::GetSettings).unwrap() {
        Msg::Settings { values, app } => (values, app),
        other => panic!("{other:?}"),
    }
}

#[test]
fn settings_survive_a_restart() {
    let dir = server_dir();
    let mut s = Server::start(dir.path());
    let mut c = s.conn();
    assert!(matches!(
        set(&mut c, &[("hibernate-after", "2h")]),
        Msg::Edited { .. }
    ));
    match set(&mut c, &[("font-size", "12")]) {
        Msg::Error { code, message } => {
            assert_eq!(code, ErrorCode::Unsupported);
            assert!(message.contains("hibernate-after"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    s.kill();
    let _old = s;
    let s = Server::start(dir.path());
    let (values, app) = get(&mut s.conn());
    assert_eq!(
        values.get("hibernate-after").map(String::as_str),
        Some("2h")
    );
    assert!(!values.contains_key("font-size"));
    assert!(!app);
}

#[test]
fn an_attached_apps_settings_win() {
    let dir = server_dir();
    let s = Server::start(dir.path());
    let mut c = s.conn();
    set(&mut c, &[("hibernate-after", "2h")]);
    // The app attaches, then pushes its own values, as it does at attach.
    let mut app = s.conn();
    assert!(matches!(
        app.request(Msg::AttachApp).unwrap(),
        Msg::AppAttached
    ));
    let mut push = s.conn();
    set(
        &mut push,
        &[
            ("hibernate-after", "off"),
            ("zetty-hibernate-handoffs", "false"),
        ],
    );
    let (values, attached) = get(&mut c);
    assert!(attached, "the app is attached");
    assert_eq!(
        values.get("hibernate-after").map(String::as_str),
        Some("off")
    );
    assert_eq!(
        values.get("zetty-hibernate-handoffs").map(String::as_str),
        Some("false")
    );
}
