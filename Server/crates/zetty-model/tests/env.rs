//! `EnvDirective`'s rule (the app's `EnvDirectiveTests`, and the pairs
//! Swift pinned in zetty-config's fixtures).

use std::collections::BTreeMap;

use zetty_model::env::{pair_valid, sanitized};

#[test]
fn accepts_ordinary_pairs() {
    assert!(pair_valid(
        "CLAUDE_CONFIG_DIR",
        "/Users/x/.zetty/accounts/work"
    ));
    assert!(pair_valid("FOO", "bar baz"));
}

#[test]
fn rejects_empty_key_or_value() {
    assert!(!pair_valid("", "v"));
    assert!(!pair_valid("   ", "v"));
    assert!(!pair_valid("K", ""));
    assert!(!pair_valid("K", "   "));
}

#[test]
fn rejects_newlines_and_carriage_returns() {
    assert!(!pair_valid("K", "a\nb"));
    assert!(!pair_valid("K", "a\r\nb"));
    assert!(!pair_valid("K\n", "v"));
    assert!(!pair_valid("K", "a\rb"));
}

#[test]
fn rejects_control_characters() {
    assert!(!pair_valid("K", "a\u{0}b"));
    assert!(!pair_valid("K", "a\tb"));
    assert!(!pair_valid("K", "a\u{7f}b"));
}

#[test]
fn rejects_equals_in_key() {
    assert!(!pair_valid("A=B", "v"));
    assert!(pair_valid("A", "B=C"));
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn sanitized_drops_only_the_bad_pairs() {
    let env = map(&[
        ("GOOD", "/tmp/ok"),
        ("BAD", "a\nb"),
        ("ALSO_GOOD", "x"),
        ("EMPTY", ""),
    ]);
    assert_eq!(
        sanitized(&env),
        map(&[("GOOD", "/tmp/ok"), ("ALSO_GOOD", "x")])
    );
}

#[test]
fn sanitized_is_identity_on_clean_input() {
    let env = map(&[("A", "1"), ("B", "2")]);
    assert_eq!(sanitized(&env), env);
}

#[test]
fn env_pairs_match_the_swift_fixture() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../zetty-config/tests/fixtures/env-pairs.json"
    );
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(cases.len() > 10);
    for c in cases {
        let pair = c["pair"].as_array().unwrap();
        let (k, v) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
        assert_eq!(
            pair_valid(k, v),
            c["valid"].as_bool().unwrap(),
            "{k:?} = {v:?}"
        );
    }
}
