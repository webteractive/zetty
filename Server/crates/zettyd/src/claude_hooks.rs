//! Zetty's hooks in a Claude Code `settings.json`: shared by `zetty-rs
//! hooks` and `zettyd setup`. A settings file that links elsewhere (kept in
//! a dotfiles repo) stays a link.

use std::path::Path;

use serde_json::{Map, Value, json};
use zetty_model::agents::quote;

/// Claude Code's events, the state each reports, and their matcher.
pub const EVENTS: [(&str, &str, Option<&str>); 8] = [
    ("SessionStart", "idle", None),
    ("UserPromptSubmit", "running", None),
    ("PreToolUse", "running", None),
    ("PostToolUse", "running", None),
    ("PermissionRequest", "needsAttention", None),
    (
        "Notification",
        "needsAttention",
        Some("permission_prompt|elicitation_dialog"),
    ),
    ("Stop", "idle", None),
    ("SessionEnd", "ended", None),
];

/// Whether a hook command is one of ours: `zetty-rs` (or `zetty`), quoted
/// or not, wherever it lives, then `hook claude`.
pub fn is_ours(command: &str) -> bool {
    let (program, rest) = match command.strip_prefix('\'') {
        Some(q) => match q.split_once('\'') {
            Some((p, rest)) => (p, rest),
            None => return false,
        },
        None => command.split_once(' ').unwrap_or((command, "")),
    };
    let name = Path::new(program).file_name().and_then(|n| n.to_str());
    matches!(name, Some("zetty-rs" | "zetty")) && rest.trim_start().starts_with("hook claude ")
}

fn group_is_ours(group: &Value) -> bool {
    group["hooks"].as_array().is_some_and(|hooks| {
        hooks
            .iter()
            .any(|h| h["command"].as_str().is_some_and(is_ours))
    })
}

pub fn read_settings(file: &Path) -> Result<Option<Map<String, Value>>, String> {
    match std::fs::read(file) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(m)) => Ok(Some(m)),
            _ => Err(format!(
                "{} is not a JSON object; left as it is",
                file.display()
            )),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", file.display())),
    }
}

/// Writes the settings back, only if they changed. The user's file is
/// replaced through a temporary one, keeping its mode, with no backup left
/// beside it; one that links elsewhere (kept in a dotfiles repo) stays a
/// link, its target replaced in place. A new one gets the usual mode.
pub fn write_settings(file: &Path, settings: &Map<String, Value>) -> Result<bool, String> {
    let fail = |e: std::io::Error| format!("cannot write {}: {e}", file.display());
    let mut bytes = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    let linked = std::fs::symlink_metadata(file).is_ok_and(|m| m.file_type().is_symlink());
    let target = if linked {
        std::fs::canonicalize(file).map_err(|e| {
            format!(
                "{} links to a file that cannot be reached: {e}",
                file.display()
            )
        })?
    } else {
        file.to_path_buf()
    };
    if std::fs::read(&target).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    if target.exists() {
        replace_in_place(&target, &bytes).map_err(fail)?;
    } else {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        write_new(file, &bytes).map_err(fail)?;
    }
    Ok(true)
}

/// Creates `file` whole (through a temporary file beside it), with the
/// mode any new file gets.
fn write_new(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = file.with_file_name(format!(".{name}.{}.zetty.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let written = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Replaces `target` with `bytes` through a temporary file beside it,
/// keeping its permissions.
pub fn replace_in_place(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mode = std::fs::metadata(target)?.permissions();
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = target.with_file_name(format!(".{name}.{}.zetty.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let written = f
        .write_all(bytes)
        .and_then(|()| f.set_permissions(mode))
        .and_then(|()| f.sync_all())
        .and_then(|()| std::fs::rename(&tmp, target));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// A warning when `program` lives in a cargo build folder (an ancestor
/// holds cargo's `CACHEDIR.TAG`): every hook would name it, and `cargo
/// clean` would break each one.
pub fn build_folder_warning(program: &Path) -> Option<String> {
    let target = program
        .ancestors()
        .skip(1)
        .find(|d| d.join("CACHEDIR.TAG").is_file())?;
    Some(format!(
        "warning: the hooks run {}, in the build folder {}: `cargo clean` there breaks every Claude hook until they are installed again from an installed zetty-rs",
        program.display(),
        target.display()
    ))
}

/// The group of hooks for each event, with `program` as the command.
fn our_group(program: &str, status: &str, matcher: Option<&str>) -> Value {
    let mut group = json!({"hooks": [{"type": "command", "command": format!("{} hook claude {status}", quote(program))}]});
    if let Some(m) = matcher {
        group["matcher"] = json!(m);
    }
    group
}

/// Adds (or updates) our hook to every event, with `program` (a
/// `zetty-rs`) as the command. Whether the file changed. An event whose
/// value is not a list leaves the whole file as it is.
pub fn install(file: &Path, program: &str) -> Result<bool, String> {
    let mut settings = read_settings(file)?.unwrap_or_default();
    let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
    let Some(hooks) = hooks.as_object_mut() else {
        return Err(format!(
            "{}: \"hooks\" is not an object; left as it is",
            file.display()
        ));
    };
    let odd: Vec<&str> = EVENTS
        .iter()
        .map(|(event, _, _)| *event)
        .filter(|event| hooks.get(*event).is_some_and(|v| !v.is_array()))
        .collect();
    if !odd.is_empty() {
        return Err(format!(
            "{}: the hooks for {} are not a list; left as it is",
            file.display(),
            odd.join(", ")
        ));
    }
    for (event, status, matcher) in EVENTS {
        let group = our_group(program, status, matcher);
        let groups = hooks.entry(event).or_insert_with(|| json!([]));
        let Some(groups) = groups.as_array_mut() else {
            continue;
        };
        match groups.iter_mut().find(|g| group_is_ours(g)) {
            Some(ours) => update_group(ours, group),
            None => groups.push(group),
        }
    }
    write_settings(file, &settings)
}

/// Brings a group holding our hook up to date with `fresh`: our command
/// and matcher replaced, any command the user added to it kept.
fn update_group(ours: &mut Value, fresh: Value) {
    let ours_now = fresh["hooks"][0].clone();
    if let Some(inner) = ours["hooks"].as_array_mut() {
        let at = inner
            .iter()
            .position(|h| h["command"].as_str().is_some_and(is_ours))
            .unwrap_or(0);
        inner.retain(|h| !h["command"].as_str().is_some_and(is_ours));
        inner.insert(at.min(inner.len()), ours_now);
    }
    match (ours.as_object_mut(), fresh.get("matcher")) {
        (Some(group), Some(m)) => {
            group.insert("matcher".into(), m.clone());
        }
        (Some(group), None) => {
            group.remove("matcher");
        }
        (None, _) => {}
    }
}

/// Takes our hooks out, leaving everyone else's. Whether the file changed;
/// a missing file is left missing, and one with none of ours is not
/// rewritten (no reformatting, no mode change, no backup).
pub fn uninstall(file: &Path) -> Result<bool, String> {
    let Some(mut settings) = read_settings(file)? else {
        return Ok(false);
    };
    let mut removed = false;
    if let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) {
        for (event, _, _) in EVENTS {
            let Some(groups) = hooks.get_mut(event).and_then(Value::as_array_mut) else {
                continue;
            };
            for g in groups.iter_mut() {
                if let Some(inner) = g.get_mut("hooks").and_then(Value::as_array_mut) {
                    let before = inner.len();
                    inner.retain(|h| !h["command"].as_str().is_some_and(is_ours));
                    removed |= inner.len() != before;
                }
            }
            groups.retain(|g| !g["hooks"].as_array().is_some_and(Vec::is_empty));
            if groups.is_empty() {
                hooks.remove(event);
            }
        }
        if hooks.is_empty() {
            settings.remove("hooks");
        }
    }
    if !removed {
        return Ok(false);
    }
    write_settings(file, &settings)
}

/// How many of the events carry our hook.
pub fn installed_events(file: &Path) -> Result<usize, String> {
    let settings = Value::Object(read_settings(file)?.unwrap_or_default());
    Ok(EVENTS
        .iter()
        .filter(|(event, _, _)| {
            settings["hooks"][*event]
                .as_array()
                .is_some_and(|gs| gs.iter().any(group_is_ours))
        })
        .count())
}
