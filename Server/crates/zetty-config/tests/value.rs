use zetty_config::value::{SettingApplies, SettingKind, SettingValue, parse_bool, parse_duration};

#[test]
fn values_display_plainly() {
    assert_eq!(SettingValue::Number(900.0).display(), "900");
    assert_eq!(SettingValue::Number(1.5).display(), "1.5");
    assert_eq!(SettingValue::Number(-2.0).display(), "-2");
    assert_eq!(
        SettingValue::List(vec!["a".into(), "b".into()]).display(),
        "a, b"
    );
    assert_eq!(SettingValue::Null.display(), "-");
    assert_eq!(SettingValue::Bool(true).display(), "true");
    assert_eq!(SettingValue::String("x y".into()).display(), "x y");
    // P5: Rust's own form past 1e15.
    assert_eq!(SettingValue::Number(1e15).display(), "1000000000000000");
}

#[test]
fn a_whole_number_serializes_without_a_point() {
    assert_eq!(
        serde_json::to_string(&SettingValue::Number(7200.0)).unwrap(),
        "7200"
    );
    assert_eq!(
        serde_json::to_string(&SettingValue::Number(300.7)).unwrap(),
        "300.7"
    );
    assert_eq!(serde_json::to_string(&SettingValue::Null).unwrap(), "null");
    assert_eq!(
        serde_json::to_string(&SettingValue::List(vec!["a".into()])).unwrap(),
        r#"["a"]"#
    );
}

#[test]
fn setting_value_decodes_bool_number_string_list_null() {
    let v: Vec<SettingValue> =
        serde_json::from_str(r#"[true, 3, 2.5, "s", ["a", "b"], null]"#).unwrap();
    assert_eq!(
        v,
        vec![
            SettingValue::Bool(true),
            SettingValue::Number(3.0),
            SettingValue::Number(2.5),
            SettingValue::String("s".into()),
            SettingValue::List(vec!["a".into(), "b".into()]),
            SettingValue::Null,
        ]
    );
}

#[test]
fn kinds_have_the_names_the_report_shows() {
    let choice = SettingKind::Choice(vec!["a".into()]);
    assert_eq!(choice.name(), "choice");
    assert_eq!(choice.choices(), Some(&["a".to_string()][..]));
    assert_eq!(SettingKind::PositiveNumber.name(), "number");
    assert_eq!(SettingKind::Repeatable.name(), "repeatable");
    assert_eq!(SettingKind::Bool.choices(), None);
    assert_eq!(
        serde_json::to_string(&SettingApplies::NewPanes).unwrap(),
        r#""new-panes""#
    );
}

#[test]
fn parse_bool_is_strict() {
    assert_eq!(parse_bool(" On "), Some(true));
    assert_eq!(parse_bool("NO"), Some(false));
    assert_eq!(parse_bool("0"), Some(false));
    assert_eq!(parse_bool("ture"), None);
}

#[test]
fn parse_duration_is_strict() {
    assert_eq!(parse_duration("off"), Some(0.0));
    assert_eq!(parse_duration("15m"), Some(900.0));
    assert_eq!(parse_duration("2h"), Some(7200.0));
    assert_eq!(parse_duration("90s"), Some(90.0));
    assert_eq!(parse_duration("0.5"), Some(0.5));
    for bad in ["soon", "inf", "-1", "", "0x10", "1e300h", "false"] {
        assert_eq!(parse_duration(bad), None, "{bad}");
    }
}
