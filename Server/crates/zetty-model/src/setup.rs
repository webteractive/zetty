//! The rules `zettyd setup` applies, without touching a file: Codex's
//! `notify` line, Claude Code's plugin folders, and when the mod is copied.
//! The app's `CodexHookConfig` and `ModInstall`, for the server.

use serde_json::{Map, Value};

/// The mod's folder name, under `~/.zetty/mods` (shared with the app).
pub const MOD_NAME: &str = "zetty-bridge";
/// Where Claude Code reads extra plugin folders from.
pub const PLUGIN_DIRS_VAR: &str = "CLAUDE_CODE_PLUGIN_DIRS";
/// The CLI the mod runs for everything it asks of Zetty.
pub const BIN_VAR: &str = "ZETTY_BIN";
/// The manifest, relative to the mod's folder; its `version` decides a copy.
pub const MOD_MANIFEST: &str = ".claude-plugin/plugin.json";

/// `s` as a TOML basic string.
pub fn toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodexInstall {
    Updated(String),
    AlreadyInstalled,
}

/// Codex runs one `notify` program, so ours goes first and the rest of the
/// chain follows, for the hook to run after reporting. `ours` is the
/// program and the arguments before the chain (`zetty-rs hook codex`).
/// Ours already in the chain (under another path, or wrapped by the app)
/// is moved to the front, never added twice. A `notify` it cannot read is
/// an error, and the config is left as it is.
pub fn codex_install(config: &str, ours: &[&str]) -> Result<CodexInstall, String> {
    let mut lines: Vec<String> = config.split('\n').map(str::to_owned).collect();
    let ours: Vec<String> = ours.iter().map(|s| (*s).to_owned()).collect();
    match find_notify(&lines)? {
        Some(found) => {
            let chain = without_ours(&found.elements);
            let new = format!("{}{}", notify_line(&[ours, chain].concat()), found.after);
            if found.first == found.last && lines[found.first] == new {
                return Ok(CodexInstall::AlreadyInstalled);
            }
            lines.splice(found.first..=found.last, [new]);
        }
        None => {
            let at = lines
                .iter()
                .position(|l| l.trim_start().starts_with('['))
                // Before the file's final newline, not after it.
                .unwrap_or(lines.len() - usize::from(lines.last().is_some_and(|l| l.is_empty())));
            lines.insert(at, notify_line(&ours));
        }
    }
    Ok(CodexInstall::Updated(lines.join("\n")))
}

/// Takes our hook out of the chain and keeps everything else in it; a
/// chain left empty loses its `notify` line. `None` when ours is not there.
pub fn codex_uninstall(config: &str) -> Result<Option<String>, String> {
    let mut lines: Vec<String> = config.split('\n').map(str::to_owned).collect();
    let Some(found) = find_notify(&lines)? else {
        return Ok(None);
    };
    let chain = without_ours(&found.elements);
    if chain.len() == found.elements.len() {
        return Ok(None);
    }
    if chain.is_empty() {
        lines.drain(found.first..=found.last);
    } else {
        let new = format!("{}{}", notify_line(&chain), found.after);
        lines.splice(found.first..=found.last, [new]);
    }
    Ok(Some(lines.join("\n")))
}

pub fn codex_is_installed(config: &str) -> bool {
    let lines: Vec<String> = config.split('\n').map(str::to_owned).collect();
    matches!(find_notify(&lines), Ok(Some(f)) if without_ours(&f.elements).len() != f.elements.len())
}

fn notify_line(elements: &[String]) -> String {
    let all: Vec<String> = elements.iter().map(|s| toml_string(s)).collect();
    format!("notify = [ {} ]", all.join(", "))
}

/// The top-level `notify` array: the lines it spans, its strings, and what
/// follows its closing bracket on the last line (a comment).
struct Notify {
    first: usize,
    last: usize,
    elements: Vec<String>,
    after: String,
}

/// What follows `notify =` on a line; `None` for any other key, such as
/// `notify_level`.
fn notify_value(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("notify")?;
    rest.trim_start().strip_prefix('=')
}

fn find_notify(lines: &[String]) -> Result<Option<Notify>, String> {
    let Some(first) = lines
        .iter()
        .take_while(|l| !l.trim_start().starts_with('['))
        .position(|l| notify_value(l).is_some())
    else {
        return Ok(None);
    };
    let unreadable = || {
        format!(
            "cannot read the notify setting on line {}; left as it is",
            first + 1
        )
    };
    let value = notify_value(&lines[first]).unwrap_or_default();
    let mut text = value
        .trim_start()
        .strip_prefix('[')
        .ok_or_else(unreadable)?
        .to_owned();
    let mut last = first;
    let mut elements = Vec::new();
    loop {
        let mut rest = text.as_str();
        loop {
            rest = rest.trim_start();
            if rest.is_empty() || rest.starts_with('#') {
                break;
            }
            if let Some(after) = rest.strip_prefix(']') {
                return Ok(Some(Notify {
                    first,
                    last,
                    elements,
                    after: after.to_owned(),
                }));
            }
            if let Some(r) = rest.strip_prefix(',') {
                rest = r;
                continue;
            }
            let (s, r) = toml_str(rest).ok_or_else(unreadable)?;
            elements.push(s);
            rest = r;
        }
        last += 1;
        text = lines.get(last).ok_or_else(unreadable)?.clone();
    }
}

/// A TOML basic string (`"…"`, with only the `\"` and `\\` escapes) or
/// literal string (`'…'`) at the start of `s`, and what follows it.
fn toml_str(s: &str) -> Option<(String, &str)> {
    if let Some(body) = s.strip_prefix('\'') {
        let end = body.find('\'')?;
        return Some((body[..end].to_owned(), &body[end + 1..]));
    }
    let body = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = body.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &body[i + 1..])),
            '\\' => match chars.next()?.1 {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                _ => return None,
            },
            c => out.push(c),
        }
    }
    None
}

/// The chain without our `<…/zetty-rs> hook codex`, wherever it sits.
fn without_ours(elements: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(elements.len());
    let mut i = 0;
    while i < elements.len() {
        let ours = std::path::Path::new(&elements[i])
            .file_name()
            .is_some_and(|n| n == "zetty-rs")
            && elements.get(i + 1).is_some_and(|e| e == "hook")
            && elements.get(i + 2).is_some_and(|e| e == "codex");
        if ours {
            i += 3;
        } else {
            out.push(elements[i].clone());
            i += 1;
        }
    }
    out
}

/// `existing` with `mod_path` last, or taken out when `enabled` is false;
/// `None` means unset. Keeps folders the user listed, never stacks ours.
pub fn plugin_dirs(existing: Option<&str>, mod_path: &str, enabled: bool) -> Option<String> {
    let mut paths: Vec<&str> = existing
        .unwrap_or("")
        .split(':')
        .filter(|p| !p.is_empty() && *p != mod_path)
        .collect();
    if enabled {
        paths.push(mod_path);
    }
    (!paths.is_empty()).then(|| paths.join(":"))
}

/// Claude applies a settings file's `env` over the process environment, so
/// one that lists its own plugin folders gets the mod merged in (or taken
/// out). Settings without that key are left alone. Whether they changed.
pub fn settings_loading_mod(
    settings: &mut Map<String, Value>,
    mod_path: &str,
    enabled: bool,
) -> bool {
    let Some(env) = settings.get_mut("env").and_then(Value::as_object_mut) else {
        return false;
    };
    let Some(existing) = env.get(PLUGIN_DIRS_VAR).and_then(Value::as_str) else {
        return false;
    };
    let merged = plugin_dirs(Some(existing), mod_path, enabled);
    if merged.as_deref() == Some(existing) {
        return false;
    }
    match merged {
        Some(v) => env.insert(PLUGIN_DIRS_VAR.into(), Value::String(v)),
        None => env.remove(PLUGIN_DIRS_VAR),
    };
    true
}

/// The `version` a plugin manifest declares.
pub fn mod_version(manifest: &[u8]) -> Option<String> {
    serde_json::from_slice::<Value>(manifest).ok()?["version"]
        .as_str()
        .map(str::to_owned)
}

/// Whether the shipped mod must be copied over the installed one: any
/// version difference, a downgrade included.
pub fn mod_needs_install(shipped: Option<&[u8]>, installed: Option<&[u8]>) -> bool {
    let Some(wanted) = shipped.and_then(mod_version) else {
        return false;
    };
    installed.and_then(mod_version) != Some(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: [&str; 3] = ["/opt/zetty/bin/zetty-rs", "hook", "codex"];

    /// The app's `CodexHookConfigTests`, with our hook in front.
    #[test]
    fn codex_notify_matches_the_app() {
        let original = r#"notify = [ "/apps/Sky.app/bin", "turn-ended" ]"#;
        let Ok(CodexInstall::Updated(text)) = codex_install(original, &OURS) else {
            panic!()
        };
        assert_eq!(
            text,
            r#"notify = [ "/opt/zetty/bin/zetty-rs", "hook", "codex", "/apps/Sky.app/bin", "turn-ended" ]"#
        );
        assert!(codex_is_installed(&text));
        assert_eq!(codex_uninstall(&text).unwrap().as_deref(), Some(original));

        let cfg = "model = \"gpt-5\"\n[tui]\ntheme = \"dark\"";
        let Ok(CodexInstall::Updated(text)) = codex_install(cfg, &OURS) else {
            panic!()
        };
        assert!(text.contains(r#"notify = [ "/opt/zetty/bin/zetty-rs", "hook", "codex" ]"#));
        assert_eq!(
            codex_install(&text, &OURS),
            Ok(CodexInstall::AlreadyInstalled)
        );
        let restored = codex_uninstall(&text).unwrap().unwrap();
        assert!(!codex_is_installed(&restored));
        assert_eq!(restored, cfg);
        assert_eq!(codex_uninstall(&restored), Ok(None));
    }

    #[test]
    fn a_moved_zetty_rs_is_swapped_not_chained() {
        let old = r#"notify = [ "/old/zetty-rs", "hook", "codex", "/apps/Sky", "x" ]"#;
        let Ok(CodexInstall::Updated(text)) = codex_install(old, &OURS) else {
            panic!()
        };
        assert_eq!(
            text,
            r#"notify = [ "/opt/zetty/bin/zetty-rs", "hook", "codex", "/apps/Sky", "x" ]"#
        );
    }

    #[test]
    fn a_path_with_quotes_stays_valid_toml() {
        let Ok(CodexInstall::Updated(text)) =
            codex_install("", &[r#"/a "b"\c/zetty-rs"#, "hook", "codex"])
        else {
            panic!()
        };
        assert!(
            text.starts_with(r#"notify = [ "/a \"b\"\\c/zetty-rs", "hook", "codex" ]"#),
            "{text}"
        );
        assert!(codex_is_installed(&text));
    }

    #[test]
    fn literal_strings_and_trailing_comments_are_read() {
        let Ok(CodexInstall::Updated(text)) =
            codex_install("notify = ['/bin/x', \"y\"] # keep\n", &OURS)
        else {
            panic!()
        };
        assert_eq!(
            text,
            "notify = [ \"/opt/zetty/bin/zetty-rs\", \"hook\", \"codex\", \"/bin/x\", \"y\" ] # keep\n"
        );
        assert!(
            codex_install("notify = [ \"a\"\n", &OURS).is_err(),
            "no closing bracket"
        );
    }

    #[test]
    fn plugin_dirs_keep_the_users_and_never_stack() {
        assert_eq!(plugin_dirs(None, "/m", true).as_deref(), Some("/m"));
        assert_eq!(
            plugin_dirs(Some("/a:/m"), "/m", true).as_deref(),
            Some("/a:/m")
        );
        assert_eq!(
            plugin_dirs(Some("/m:/a"), "/m", false).as_deref(),
            Some("/a")
        );
        assert_eq!(plugin_dirs(Some("/m"), "/m", false), None);
    }

    #[test]
    fn any_version_change_copies() {
        let v = |s: &str| format!(r#"{{"version":"{s}"}}"#).into_bytes();
        assert!(mod_needs_install(Some(&v("2")), None));
        assert!(mod_needs_install(Some(&v("1")), Some(&v("2"))));
        assert!(!mod_needs_install(Some(&v("2")), Some(&v("2"))));
        assert!(!mod_needs_install(None, None));
    }
}
