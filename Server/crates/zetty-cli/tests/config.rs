//! `config` with no app attached: the server's own settings (the keys the
//! agent features it runs read), set and read through zettyd.

mod common;

use common::*;

#[test]
#[ignore = "zettyd reads the config file now; Task 11 of slice 2 replaces this with config_set_without_an_app_writes_the_file"]
fn config_set_hibernate_after_works_without_an_app() {
    let s = plain();
    let out = ok(s.run(&["config", "set", "hibernate-after", "2h"]));
    assert!(out.contains("hibernate-after"), "{out}");
    let got = ok(s.run(&["config", "get", "hibernate-after"]));
    assert!(got.contains("2h"), "{got}");
    let json: serde_json::Value =
        serde_json::from_str(&ok(s.run(&["config", "get", "--json", "hibernate-after"]))).unwrap();
    assert_eq!(json["key"], "hibernate-after");
    assert_eq!(json["value"], "2h");
    assert_eq!(json["scope"], "server");
    // Every other key is the app's.
    let o = s.run(&["config", "set", "font-size", "12"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("only hibernate-after, zetty-hibernate-handoffs and preserve-sessions"),
        "{err}"
    );
}
