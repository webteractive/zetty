//! The agent hook: harnesses run `zetty-rs hook <harness> <state>` and it
//! reports to the server for the pane it runs in. And `zetty-rs hooks`,
//! which installs that hook into Claude Code's settings.

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use zetty_model::agents::{AgentState, Harness, quote};
use zetty_proto::Msg;
use zettyd::client::Conn;
use zettyd::dirs::ServerDirs;

use crate::client::{CliError, EXIT_ERROR};

/// A hook must never hold up its harness.
const HOOK_TIMEOUT: Duration = Duration::from_secs(1);
const PAYLOAD_MAX: u64 = 1 << 20;

/// Claude Code's events, the state each reports, and their matcher.
pub const CLAUDE_EVENTS: [(&str, &str, Option<&str>); 8] = [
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

/// Reports one hook firing. Always succeeds, silently: outside a server
/// pane, with no server, or with a payload it cannot use, it does nothing.
pub fn report(harness: &str, state: &str) -> u8 {
    let _ = try_report(harness, state);
    0
}

fn try_report(harness: &str, state: &str) -> Option<()> {
    let pane = std::env::var("ZETTY_PANE").ok().filter(|p| !p.is_empty())?;
    let state = AgentState::parse(state)?;
    let mut payload = String::new();
    if !std::io::stdin().is_terminal() {
        std::io::stdin()
            .take(PAYLOAD_MAX)
            .read_to_string(&mut payload)
            .ok()?;
    }
    let payload: Map<String, Value> = serde_json::from_str(&payload).unwrap_or_default();
    let text = |k: &str| {
        payload
            .get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let event = text("hook_event_name");
    // Decisions only: Claude also notifies when it has sat idle a while.
    if event == Some("Notification")
        && let Some(kind) = text("notification_type")
        && !matches!(kind, "permission_prompt" | "elicitation_dialog")
    {
        return Some(());
    }
    // Which loop asked, so a subagent's tool call cannot clear another
    // loop's pending prompt.
    let loop_id = matches!(
        event,
        Some("PreToolUse" | "PostToolUse" | "PermissionRequest" | "Notification")
    )
    .then(|| text("agent_id").unwrap_or("main").to_owned());
    let harness = Harness::from(harness.to_owned());
    // "" is a real answer: the variable is unset, so the default login.
    let config = harness
        .config_var()
        .map(|v| std::env::var(v).unwrap_or_default());
    let cwd = text("cwd")
        .map(str::to_owned)
        .or_else(|| std::env::var("PWD").ok())
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|d| d.display().to_string())
        });
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    let report = json!({
        "pane": pane, "harness": harness, "state": state, "at": at,
        "session": text("session_id"), "cwd": cwd, "loop": loop_id, "config": config,
    });
    let dirs = ServerDirs::resolve().ok()?;
    let mut conn = Conn::connect_within(&dirs.socket, "zetty-rs hook", HOOK_TIMEOUT).ok()?;
    conn.request(Msg::AgentReport { report }).ok()?;
    Some(())
}

/// Claude Code's config folder: `--claude-dir`, else `$CLAUDE_CONFIG_DIR`,
/// else `~/.claude`.
fn claude_dir(given: Option<PathBuf>) -> Result<PathBuf, CliError> {
    if let Some(d) = given {
        return Ok(d);
    }
    if let Some(d) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(d));
    }
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .ok_or_else(|| CliError::new(EXIT_ERROR, "HOME is not set; pass --claude-dir"))?;
    Ok(PathBuf::from(home).join(".claude"))
}

fn our_command(status: &str) -> Result<String, CliError> {
    let exe = std::env::current_exe()
        .and_then(|e| e.canonicalize())
        .map_err(|e| CliError::new(EXIT_ERROR, format!("cannot tell where zetty-rs is: {e}")))?;
    Ok(format!(
        "{} hook claude {status}",
        quote(&exe.display().to_string())
    ))
}

/// Whether a hook command is one of ours: `zetty-rs` (or `zetty`), quoted
/// or not, wherever it lives, then `hook claude`.
fn is_ours(command: &str) -> bool {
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

fn read_settings(file: &Path) -> Result<Option<Map<String, Value>>, CliError> {
    match std::fs::read(file) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(m)) => Ok(Some(m)),
            _ => Err(CliError::new(
                EXIT_ERROR,
                format!("{} is not a JSON object; left as it is", file.display()),
            )),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(CliError::new(
            EXIT_ERROR,
            format!("cannot read {}: {e}", file.display()),
        )),
    }
}

/// Writes the settings back, only if they changed. A `settings.json` that
/// links elsewhere (kept in a dotfiles repo) stays a link: its target is
/// replaced in place, keeping its mode, with no backup left beside it.
fn write_settings(file: &Path, settings: &Map<String, Value>) -> Result<bool, CliError> {
    let fail = |e: std::io::Error| {
        CliError::new(EXIT_ERROR, format!("cannot write {}: {e}", file.display()))
    };
    let mut bytes = serde_json::to_vec_pretty(settings)
        .map_err(|e| CliError::new(EXIT_ERROR, e.to_string()))?;
    bytes.push(b'\n');
    let linked = std::fs::symlink_metadata(file).is_ok_and(|m| m.file_type().is_symlink());
    let target = if linked {
        std::fs::canonicalize(file).map_err(|e| {
            CliError::new(
                EXIT_ERROR,
                format!(
                    "{} links to a file that cannot be reached: {e}",
                    file.display()
                ),
            )
        })?
    } else {
        file.to_path_buf()
    };
    if std::fs::read(&target).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    if linked {
        replace_in_place(&target, &bytes).map_err(fail)?;
    } else {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        zettyd::durable::write(file, &bytes).map_err(fail)?;
    }
    Ok(true)
}

/// Replaces `target` with `bytes` through a temporary file beside it,
/// keeping its permissions.
fn replace_in_place(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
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

pub fn install(dir: Option<PathBuf>) -> Result<u8, CliError> {
    let file = claude_dir(dir)?.join("settings.json");
    let mut settings = read_settings(&file)?.unwrap_or_default();
    let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
    let Some(hooks) = hooks.as_object_mut() else {
        return Err(CliError::new(
            EXIT_ERROR,
            format!(
                "{}: \"hooks\" is not an object; left as it is",
                file.display()
            ),
        ));
    };
    for (event, status, matcher) in CLAUDE_EVENTS {
        let mut group = json!({"hooks": [{"type": "command", "command": our_command(status)?}]});
        if let Some(m) = matcher {
            group["matcher"] = json!(m);
        }
        let groups = hooks.entry(event).or_insert_with(|| json!([]));
        let Some(groups) = groups.as_array_mut() else {
            continue;
        };
        match groups.iter_mut().find(|g| group_is_ours(g)) {
            Some(ours) => *ours = group,
            None => groups.push(group),
        }
    }
    let changed = write_settings(&file, &settings)?;
    println!(
        "claude hooks {} in {}",
        if changed {
            "installed"
        } else {
            "already installed"
        },
        file.display()
    );
    Ok(0)
}

pub fn uninstall(dir: Option<PathBuf>) -> Result<u8, CliError> {
    let file = claude_dir(dir)?.join("settings.json");
    let Some(mut settings) = read_settings(&file)? else {
        println!("claude hooks not installed in {}", file.display());
        return Ok(0);
    };
    if let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) {
        for (event, _, _) in CLAUDE_EVENTS {
            let Some(groups) = hooks.get_mut(event).and_then(Value::as_array_mut) else {
                continue;
            };
            for g in groups.iter_mut() {
                if let Some(inner) = g.get_mut("hooks").and_then(Value::as_array_mut) {
                    inner.retain(|h| !h["command"].as_str().is_some_and(is_ours));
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
    write_settings(&file, &settings)?;
    println!("claude hooks removed from {}", file.display());
    Ok(0)
}

pub fn status(dir: Option<PathBuf>) -> Result<u8, CliError> {
    let file = claude_dir(dir)?.join("settings.json");
    let settings = read_settings(&file)?.unwrap_or_default();
    let present = CLAUDE_EVENTS
        .iter()
        .filter(|(event, _, _)| {
            settings["hooks"][*event]
                .as_array()
                .is_some_and(|gs| gs.iter().any(group_is_ours))
        })
        .count();
    let word = match present {
        0 => "not installed",
        n if n == CLAUDE_EVENTS.len() => "installed",
        _ => "partly installed (run `zetty-rs hooks install`)",
    };
    println!("claude hooks {word} in {}", file.display());
    Ok(0)
}
