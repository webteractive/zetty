//! JSON written byte for byte as Swift's `JSONEncoder` with
//! `[.prettyPrinted, .sortedKeys]` writes it, so a file Zetty rewrites
//! (`.zetty/project.json`, which people commit) does not change shape:
//! `"key" : value`, two-space indent, `/` escaped, whole numbers up to
//! 2^53 without a point, keys in UTF-8 byte order, an empty container as
//! an opening line, a blank line and its close.

use std::fmt::Write;

use serde_json::Value;

pub fn to_swift_pretty(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, 0);
    out
}

fn write_value(out: &mut String, value: &Value, depth: usize) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match (n.as_u64(), n.as_i64(), n.as_f64()) {
            (Some(u), _, _) => {
                let _ = write!(out, "{u}");
            }
            (None, Some(i), _) => {
                let _ = write!(out, "{i}");
            }
            (None, None, Some(f)) => out.push_str(&swift_number(f)),
            _ => out.push_str("null"),
        },
        Value::String(s) => write_string(out, s),
        Value::Array(items) => write_container(out, '[', ']', depth, items.len(), |out, i| {
            write_value(out, &items[i], depth + 1);
        }),
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            write_container(out, '{', '}', depth, keys.len(), |out, i| {
                write_string(out, keys[i]);
                out.push_str(" : ");
                write_value(out, &map[keys[i]], depth + 1);
            });
        }
    }
}

fn write_container(
    out: &mut String,
    open: char,
    close: char,
    depth: usize,
    len: usize,
    mut item: impl FnMut(&mut String, usize),
) {
    let inner = "  ".repeat(depth + 1);
    out.push(open);
    out.push('\n');
    if len == 0 {
        out.push('\n');
    }
    for i in 0..len {
        out.push_str(&inner);
        item(out, i);
        out.push_str(if i + 1 < len { ",\n" } else { "\n" });
    }
    out.push_str(&"  ".repeat(depth));
    out.push(close);
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' => out.push_str("\\/"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Swift's number forms: a whole number up to 2^53 as an integer (`-0`
/// kept), otherwise the shortest digits that read back, written with an
/// exponent below 1e-4 and past 2^53 (`1e-05`, `1e+16`), positionally
/// between.
pub fn swift_number(f: f64) -> String {
    const WHOLE: f64 = 9_007_199_254_740_992.0;
    if f == 0.0 {
        return if f.is_sign_negative() { "-0" } else { "0" }.into();
    }
    if f == f.trunc() && f.abs() <= WHOLE {
        return format!("{}", f as i64);
    }
    if f.abs() >= 1e-4 && f.abs() < WHOLE {
        return format!("{f}");
    }
    let sci = format!("{f:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    format!(
        "{mantissa}e{}{:02}",
        if exp < 0 { '-' } else { '+' },
        exp.abs()
    )
}
