//! Swift's text rules as the config file needs them: what counts as
//! whitespace, how a file splits into lines, and the file's lenient
//! booleans and durations.

use zetty_model::env::is_swift_whitespace;

/// `trimmingCharacters(in: .whitespaces)`: tab and Unicode Zs only, so a
/// carriage return or line feed stays.
pub fn swift_trim(s: &str) -> &str {
    s.trim_matches(is_swift_whitespace)
}

/// The file's lines: split on `'\n'`, each with one trailing `'\r'`
/// dropped (P1: Swift read a CRLF file as a single line).
pub fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l))
}

/// The file's truthy words; anything else is false.
pub fn file_bool(raw: &str) -> bool {
    matches!(raw.to_lowercase().as_str(), "true" | "yes" | "on" | "1")
}

/// Swift's `Double(String)` for the forms the config takes: decimal and
/// exponent forms with an optional sign, never hex (P3), never
/// `inf`/`nan` (P2).
pub fn swift_number(s: &str) -> Option<f64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    let first = digits.chars().next()?;
    if !(first.is_ascii_digit() || first == '.')
        || digits.starts_with("0x")
        || digits.starts_with("0X")
    {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Swift's `Int(String)`: an optional sign and ASCII digits that fit an
/// `i64`.
pub fn swift_int(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A line break of any kind (`CharacterSet.newlines`: LF, VT, FF, CR, NEL,
/// LS, PS).
pub fn has_line_break(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            '\n' | '\u{b}' | '\u{c}' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}'
        )
    })
}

/// The largest whole-second count the app can hold (`Int(Double)` traps at
/// 2^63).
const MAX_WHOLE: f64 = 9_223_372_036_854_775_808.0;

/// A number of seconds a file or command can hold: finite, not negative,
/// below 2^63 (P2).
pub fn holdable(seconds: f64) -> Option<f64> {
    (0.0..MAX_WHOLE).contains(&seconds).then_some(seconds)
}

/// `AppConfig.parseDuration`: `90`, `90s`, `60m`, `2h` in seconds; `off`,
/// `false`, blank and anything unreadable are 0 (off).
pub fn file_duration(raw: &str) -> f64 {
    let s = swift_trim(raw).to_lowercase();
    if s.is_empty() || s == "off" || s == "false" {
        return 0.0;
    }
    let (number, scale) = split_unit(&s);
    swift_number(number)
        .filter(|v| *v >= 0.0)
        .and_then(|v| holdable(v * scale))
        .unwrap_or(0.0)
}

/// A duration's number and the seconds per unit of its suffix.
pub(crate) fn split_unit(s: &str) -> (&str, f64) {
    match s.chars().last() {
        Some('h') => (&s[..s.len() - 1], 3600.0),
        Some('m') => (&s[..s.len() - 1], 60.0),
        Some('s') => (&s[..s.len() - 1], 1.0),
        _ => (s, 1.0),
    }
}
