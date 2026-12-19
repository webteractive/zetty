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
    /// The new text, and the line to keep for uninstall: the original
    /// `notify` line ("" when there was none), or `None` to keep the backup
    /// already saved (our line was there, under another path).
    Updated {
        text: String,
        backup: Option<String>,
    },
    AlreadyInstalled,
}

/// Codex runs one `notify` program, so ours goes first and the line's old
/// elements follow, for the hook to run after reporting. `ours` is the
/// program and the arguments before the chain (`zetty-rs hook codex`).
pub fn codex_install(config: &str, ours: &[&str]) -> CodexInstall {
    let mut lines: Vec<String> = config.split('\n').map(str::to_owned).collect();
    let prefix = format!(
        "notify = [ {}",
        ours.iter()
            .map(|s| toml_string(s))
            .collect::<Vec<_>>()
            .join(", ")
    );
    match top_level_notify(&lines) {
        Some(i) => {
            if lines[i].starts_with(&prefix) && is_ours(&lines[i]) {
                return CodexInstall::AlreadyInstalled;
            }
            let (inner, backup) = match ours_tail(&lines[i]) {
                // Ours under another path: swap the head, keep the chain.
                Some(tail) => (tail, None),
                None => (array_inner(&lines[i]), Some(lines[i].clone())),
            };
            lines[i] = if inner.is_empty() {
                format!("{prefix} ]")
            } else {
                format!("{prefix}, {inner} ]")
            };
            CodexInstall::Updated {
                text: lines.join("\n"),
                backup,
            }
        }
        None => {
            let at = lines
                .iter()
                .position(|l| l.trim_start().starts_with('['))
                // Before the file's final newline, not after it.
                .unwrap_or(lines.len() - usize::from(lines.last().is_some_and(|l| l.is_empty())));
            lines.insert(at, format!("{prefix} ]"));
            CodexInstall::Updated {
                text: lines.join("\n"),
                backup: Some(String::new()),
            }
        }
    }
}

/// Puts the saved line back (or removes ours when there was none).
/// Unchanged when our line is not there.
pub fn codex_uninstall(config: &str, backup: &str) -> String {
    let mut lines: Vec<&str> = config.split('\n').collect();
    let Some(i) = lines.iter().position(|l| is_notify(l) && is_ours(l)) else {
        return config.to_owned();
    };
    if backup.is_empty() {
        lines.remove(i);
    } else {
        lines[i] = backup;
    }
    lines.join("\n")
}

pub fn codex_is_installed(config: &str) -> bool {
    config.split('\n').any(|l| is_notify(l) && is_ours(l))
}

fn is_notify(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("notify") && t.contains('=')
}

fn top_level_notify(lines: &[String]) -> Option<usize> {
    for (i, l) in lines.iter().enumerate() {
        if l.trim_start().starts_with('[') {
            return None;
        }
        if is_notify(l) {
            return Some(i);
        }
    }
    None
}

fn array_inner(line: &str) -> String {
    match (line.find('['), line.rfind(']')) {
        (Some(l), Some(r)) if l < r => line[l + 1..r].trim().to_owned(),
        _ => String::new(),
    }
}

/// The first TOML basic string in `s`, unescaped, and what follows it.
fn first_string(s: &str) -> Option<(String, &str)> {
    let s = s.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 1..])),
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

/// A `notify` line whose program is a `zetty-rs` and whose next arguments
/// are `hook`, `codex`: ours, whatever folder it is in.
fn is_ours(line: &str) -> bool {
    ours_tail(line).is_some()
}

/// For our line, the chained elements after `zetty-rs hook codex`.
fn ours_tail(line: &str) -> Option<String> {
    let inner = array_inner(line);
    let (program, rest) = first_string(&inner)?;
    let name = std::path::Path::new(&program).file_name()?.to_str()?;
    if name != "zetty-rs" {
        return None;
    }
    let rest = rest.trim_start().strip_prefix(',')?;
    let (hook, rest) = first_string(rest)?;
    let rest = rest.trim_start().strip_prefix(',')?;
    let (codex, rest) = first_string(rest)?;
    if hook != "hook" || codex != "codex" {
        return None;
    }
    let rest = rest.trim_start();
    Some(rest.strip_prefix(',').unwrap_or(rest).trim().to_owned())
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
        let CodexInstall::Updated { text, backup } = codex_install(original, &OURS) else {
            panic!()
        };
        assert_eq!(backup.as_deref(), Some(original));
        assert_eq!(
            text,
            r#"notify = [ "/opt/zetty/bin/zetty-rs", "hook", "codex", "/apps/Sky.app/bin", "turn-ended" ]"#
        );
        assert!(codex_is_installed(&text));
        assert_eq!(codex_uninstall(&text, original), original);

        let cfg = "model = \"gpt-5\"\n[tui]\ntheme = \"dark\"";
        let CodexInstall::Updated { text, backup } = codex_install(cfg, &OURS) else {
            panic!()
        };
        assert_eq!(backup.as_deref(), Some(""));
        assert!(text.contains(r#"notify = [ "/opt/zetty/bin/zetty-rs", "hook", "codex" ]"#));
        assert_eq!(codex_install(&text, &OURS), CodexInstall::AlreadyInstalled);
        let restored = codex_uninstall(&text, "");
        assert!(!codex_is_installed(&restored));
        assert_eq!(restored, cfg);
    }

    #[test]
    fn a_moved_zetty_rs_is_swapped_not_chained() {
        let old = r#"notify = [ "/old/zetty-rs", "hook", "codex", "/apps/Sky", "x" ]"#;
        let CodexInstall::Updated { text, backup } = codex_install(old, &OURS) else {
            panic!()
        };
        assert_eq!(backup, None, "the saved backup stays");
        assert_eq!(
            text,
            r#"notify = [ "/opt/zetty/bin/zetty-rs", "hook", "codex", "/apps/Sky", "x" ]"#
        );
    }

    #[test]
    fn a_path_with_quotes_stays_valid_toml() {
        let CodexInstall::Updated { text, .. } =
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
