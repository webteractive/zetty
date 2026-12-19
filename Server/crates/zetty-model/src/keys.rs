//! tmux-style key names to the bytes a pane is sent: the app's
//! `KeyNotation` (`Sources/ZettyCore/CLI/KeyNotation.swift`).

const NAMED: &[(&str, &[u8])] = &[
    ("enter", b"\r"),
    ("return", b"\r"),
    ("tab", b"\t"),
    ("btab", b"\x1b[Z"),
    ("escape", b"\x1b"),
    ("esc", b"\x1b"),
    ("space", b" "),
    ("bspace", b"\x7f"),
    ("backspace", b"\x7f"),
    ("up", b"\x1b[A"),
    ("down", b"\x1b[B"),
    ("right", b"\x1b[C"),
    ("left", b"\x1b[D"),
    ("home", b"\x1b[H"),
    ("end", b"\x1b[F"),
    ("pageup", b"\x1b[5~"),
    ("pagedown", b"\x1b[6~"),
    ("delete", b"\x1b[3~"),
];

/// The bytes for key `name` (any case): a named key, or `C-a` … `C-z`;
/// `None` for anything else, so a typo is refused rather than typed.
pub fn encode(name: &str) -> Option<Vec<u8>> {
    let key = name.to_ascii_lowercase();
    if let Some((_, seq)) = NAMED.iter().find(|(n, _)| *n == key) {
        return Some(seq.to_vec());
    }
    match key.as_bytes() {
        [b'c', b'-', letter @ b'a'..=b'z'] => Some(vec![letter - b'a' + 1]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The app's table, read from its source: `"name": "sequence",` lines.
    fn app_table() -> Vec<(String, Vec<u8>)> {
        let src = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../Sources/ZettyCore/CLI/KeyNotation.swift"
        ))
        .unwrap();
        let body = &src[src.find("named: [String: String] = [").unwrap()..];
        let body = &body[..body.find("]\n").unwrap()];
        body.lines()
            .filter_map(|l| {
                let l = l.trim();
                let (name, rest) = l.strip_prefix('"')?.split_once("\": \"")?;
                let seq = &rest[..rest.rfind('"')?];
                let seq = seq
                    .replace("\\u{1b}", "\x1b")
                    .replace("\\u{7f}", "\x7f")
                    .replace("\\r", "\r")
                    .replace("\\t", "\t");
                Some((name.to_owned(), seq.into_bytes()))
            })
            .collect()
    }

    #[test]
    fn keys_match_the_app() {
        let table = app_table();
        assert!(table.len() >= 18, "{table:?}");
        for (name, seq) in &table {
            assert_eq!(encode(name).as_deref(), Some(seq.as_slice()), "{name}");
            assert_eq!(
                encode(&name.to_uppercase()).as_deref(),
                Some(seq.as_slice()),
                "{name} in capitals"
            );
        }
        assert_eq!(encode("C-a"), Some(vec![1]));
        assert_eq!(encode("c-z"), Some(vec![0x1a]));
        for bad in ["", "C-", "C-1", "C-ab", "f13", "enterx"] {
            assert_eq!(encode(bad), None, "{bad:?}");
        }
    }
}
