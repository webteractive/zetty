//! `zetty config`'s arguments and output, as the Swift CLI pinned them
//! (`config-cli.jsonl`; the CLI itself moves in slice 4).

mod common;

use common::fixture;
use zetty_config::report::{Action, ConfigReport, parse_args, render};

#[test]
fn config_cli_matches_the_swift_fixture() {
    let mut parsed = 0;
    let mut rendered = 0;
    for line in fixture("config-cli.jsonl").lines() {
        let row: serde_json::Value = serde_json::from_str(line).unwrap();
        let (case, want) = (&row["case"], &row["result"]);
        if let Some(args) = case.get("args") {
            let args: Vec<String> = serde_json::from_value(args.clone()).unwrap();
            match (parse_args(&args), want.get("command"), want.get("usage")) {
                (Ok((command, _)), Some(pinned), _) => {
                    assert_eq!(&serde_json::to_value(&command).unwrap(), pinned, "{args:?}")
                }
                (Err(e), _, Some(pinned)) => assert_eq!(e.0, pinned.as_str().unwrap(), "{args:?}"),
                (got, ..) => panic!("{args:?}: got {got:?}, want {want}"),
            }
            parsed += 1;
        } else {
            let r = &case["render"];
            let report: ConfigReport = serde_json::from_value(r["report"].clone()).unwrap();
            let action: Action = serde_json::from_value(r["action"].clone()).unwrap();
            let text = render(&report, r["json"].as_bool().unwrap(), action);
            assert_eq!(text, want["text"].as_str().unwrap(), "{r}");
            rendered += 1;
        }
    }
    assert!(
        parsed >= 25 && rendered >= 8,
        "{parsed} parsed, {rendered} rendered"
    );
}

#[test]
fn json_mode_is_only_for_reading() {
    assert!(parse_args(&["list".into(), "--json".into()]).unwrap().1);
    assert!(
        parse_args(&["get".into(), "--json".into(), "k".into()])
            .unwrap()
            .1
    );
    assert!(!parse_args(&["get".into(), "k".into()]).unwrap().1);
}
