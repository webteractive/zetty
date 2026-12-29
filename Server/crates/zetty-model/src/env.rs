//! The app's `EnvDirective`: which environment pairs may be rendered into a
//! Ghostty `env = KEY=VALUE` line or typed into a shell. libghostty checks
//! its config all-or-nothing, so one bad line drops every directive
//! (session preservation's `command` included): a bad pair is dropped
//! before it gets there, not repaired after.

use std::collections::BTreeMap;

/// Swift's `CharacterSet.whitespaces`: tab and the Unicode space
/// separators (Zs), and not line breaks.
pub fn is_swift_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

fn blank(s: &str) -> bool {
    s.chars().all(is_swift_whitespace)
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}')
}

/// Neither half blank, no `=` in the key (Ghostty splits on the first),
/// no control character in either (a line break would inject a line).
pub fn pair_valid(key: &str, value: &str) -> bool {
    !blank(key) && !blank(value) && !key.contains('=') && !has_control(key) && !has_control(value)
}

/// The pairs `pair_valid` keeps: dropping one loses a variable, passing it
/// through loses every pane's session.
pub fn sanitized(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    env.iter()
        .filter(|(k, v)| pair_valid(k, v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}
