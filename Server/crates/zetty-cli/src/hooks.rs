//! The agent hook: harnesses run `zetty-rs hook <harness> <state>` and it
//! reports to the server for the pane it runs in. And `zetty-rs hooks`,
//! which installs that hook into Claude Code's settings.

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use zetty_model::agents::{AgentState, Harness};
use zetty_proto::Msg;
use zettyd::claude_hooks;
use zettyd::client::Conn;
use zettyd::dirs::ServerDirs;

use crate::client::{CliError, EXIT_ERROR};

/// A hook must never hold up its harness.
const HOOK_TIMEOUT: Duration = Duration::from_secs(1);
const PAYLOAD_MAX: u64 = 1 << 20;

/// Reports one hook firing. Always succeeds, silently: outside a server
/// pane, with no server, or with a payload it cannot use, it does nothing.
pub fn report(harness: &str, state: &str) -> u8 {
    let _ = try_report(harness, state);
    0
}

fn try_report(harness: &str, state: &str) -> Option<()> {
    std::env::var("ZETTY_PANE").ok().filter(|p| !p.is_empty())?;
    let mut payload = String::new();
    if !std::io::stdin().is_terminal() {
        std::io::stdin()
            .take(PAYLOAD_MAX)
            .read_to_string(&mut payload)
            .ok()?;
    }
    let payload: Map<String, Value> = serde_json::from_str(&payload).unwrap_or_default();
    send(harness, state, &payload)
}

/// `zetty-rs hook codex <chain…> <json>`, Codex's `notify`: Codex gives its
/// JSON as the last argument once a turn ends. Reports the pane idle with
/// the thread as its session, then runs the program it was chained in front
/// of (the user's or the app's notify) with that JSON, as the app's hook
/// does. Always succeeds, silently.
pub fn codex(args: &[String]) -> u8 {
    let Some((json, chain)) = args.split_last() else {
        return 0;
    };
    if std::env::var("ZETTY_PANE").is_ok_and(|p| !p.is_empty()) {
        let given: Map<String, Value> = serde_json::from_str(json).unwrap_or_default();
        let mut payload = Map::new();
        for (from, to) in [("thread-id", "session_id"), ("cwd", "cwd")] {
            if let Some(v) = given.get(from) {
                payload.insert(to.into(), v.clone());
            }
        }
        let _ = send("codex", "idle", &payload);
    }
    if let Some((program, rest)) = chain.split_first() {
        use std::os::unix::process::CommandExt;
        // Only returns on failure, which the hook keeps to itself.
        let _ = std::process::Command::new(program)
            .args(rest)
            .arg(json)
            .exec();
    }
    0
}

/// Sends one report for `$ZETTY_PANE` from a harness's payload.
fn send(harness: &str, state: &str, payload: &Map<String, Value>) -> Option<()> {
    let pane = std::env::var("ZETTY_PANE").ok().filter(|p| !p.is_empty())?;
    let state = AgentState::parse(state)?;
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

/// This zetty-rs, named through `current` when it is an installed
/// version's (`update::stable_bin`): the next update prunes the version.
fn our_program() -> Result<String, CliError> {
    let exe = std::env::current_exe()
        .and_then(|e| e.canonicalize())
        .map_err(|e| CliError::new(EXIT_ERROR, format!("cannot tell where zetty-rs is: {e}")))?;
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return Ok(exe.display().to_string());
    };
    Ok(zettyd::update::stable_bin(dir)
        .join(name)
        .display()
        .to_string())
}

fn cli_err(e: String) -> CliError {
    CliError::new(EXIT_ERROR, e)
}

pub fn install(dir: Option<PathBuf>) -> Result<u8, CliError> {
    let file = claude_dir(dir)?.join("settings.json");
    let program = our_program()?;
    let changed = claude_hooks::install(&file, &program).map_err(cli_err)?;
    if let Some(w) = claude_hooks::build_folder_warning(Path::new(&program)) {
        eprintln!("{w}");
    }
    let word = if changed {
        "installed"
    } else {
        "already installed"
    };
    outln!("claude hooks {word} in {}", file.display());
    Ok(0)
}

pub fn uninstall(dir: Option<PathBuf>) -> Result<u8, CliError> {
    let file = claude_dir(dir)?.join("settings.json");
    if claude_hooks::uninstall(&file).map_err(cli_err)? {
        outln!("claude hooks removed from {}", file.display());
    } else {
        outln!("claude hooks not installed in {}", file.display());
    }
    Ok(0)
}

pub fn status(dir: Option<PathBuf>) -> Result<u8, CliError> {
    let file = claude_dir(dir)?.join("settings.json");
    let word = match claude_hooks::installed_events(&file).map_err(cli_err)? {
        0 => "not installed",
        n if n == claude_hooks::EVENTS.len() => "installed",
        _ => "partly installed (run `zetty-rs hooks install`)",
    };
    outln!("claude hooks {word} in {}", file.display());
    Ok(0)
}
