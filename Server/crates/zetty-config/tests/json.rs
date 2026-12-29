use std::path::Path;

use zetty_config::json::to_swift_pretty;

fn fixtures() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/json"))
}

#[test]
fn json_files_are_what_the_encoder_writes() {
    let mut seen = 0;
    for entry in std::fs::read_dir(fixtures()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if !name.ends_with(".json") || name.ends_with(".input.json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(to_swift_pretty(&value), text, "{name}");
        seen += 1;
    }
    assert!(seen >= 5, "{seen} files");
}

#[test]
fn numbers_are_written_as_swift_writes_them() {
    let cases = [
        (1.0, "1"),
        (0.1, "0.1"),
        (1e20, "1e+20"),
        (1e-7, "1e-07"),
        (123456789012.5, "123456789012.5"),
        (-0.0, "-0"),
        (3e15, "3000000000000000"),
        (1e16, "1e+16"),
        (2.5e-5, "2.5e-05"),
        (0.0001, "0.0001"),
        (1e-5, "1e-05"),
        (9999999999999998.0, "9.999999999999998e+15"),
        (5e-324, "5e-324"),
        (1.7976931348623157e308, "1.7976931348623157e+308"),
        (0.30000000000000004, "0.30000000000000004"),
        (12345678901234567890.0, "1.2345678901234567e+19"),
    ];
    for (n, want) in cases {
        assert_eq!(to_swift_pretty(&serde_json::json!(n)), want, "{n:e}");
    }
}

#[test]
fn strings_and_empties_are_written_as_swift_writes_them() {
    let v = serde_json::json!(["\u{8}\u{c}\u{0}\u{1b}\"\\/", "\u{7f}\u{2028}é\t\n\r"]);
    assert_eq!(
        to_swift_pretty(&v),
        "[\n  \"\\b\\f\\u0000\\u001b\\\"\\\\\\/\",\n  \"\u{7f}\u{2028}é\\t\\n\\r\"\n]"
    );
    assert_eq!(to_swift_pretty(&serde_json::json!([])), "[\n\n]");
    assert_eq!(
        to_swift_pretty(&serde_json::json!({"a": {}, "b": [[]]})),
        "{\n  \"a\" : {\n\n  },\n  \"b\" : [\n    [\n\n    ]\n  ]\n}"
    );
}

// Swift sorts keys by their UTF-8 bytes as stored (a decomposed á sorts
// with "a"), uppercase first.
#[test]
fn keys_sort_as_swift_sorts_them() {
    let v = serde_json::json!({"b": 1, "B": 2, "a\u{301}": 3, "\u{e4}": 4, "a10": 5, "a9": 6, "\u{1d538}": 7, "\u{e000}": 8});
    let order: Vec<String> = to_swift_pretty(&v)
        .lines()
        .filter_map(|l| l.trim().split(" : ").next().map(str::to_owned))
        .filter(|k| k.starts_with('"'))
        .collect();
    assert_eq!(
        order,
        [
            "\"B\"",
            "\"a10\"",
            "\"a9\"",
            "\"a\u{301}\"",
            "\"b\"",
            "\"\u{e4}\"",
            "\"\u{e000}\"",
            "\"\u{1d538}\""
        ]
    );
}
