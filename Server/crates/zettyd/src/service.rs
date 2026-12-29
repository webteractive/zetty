//! `zettyd service install|uninstall|restart|status`: the server as a
//! per-user service, a LaunchAgent on macOS and a systemd user service
//! (with lingering, so it runs without a login) on Linux.
//!
//! A service restart or stop must never end a holder: the LaunchAgent sets
//! `AbandonProcessGroup` and the unit `KillMode=process`, so only the
//! supervisor goes, and the next one finds the holders again.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::state::StateDirs;

/// The launchd label, and the systemd unit's name without `.service`.
pub fn label() -> String {
    match std::env::var("ZETTY_SERVICE_LABEL") {
        Ok(l) if !l.is_empty() => l,
        _ if cfg!(target_os = "macos") => "co.webteractive.zetty.server".into(),
        _ => "zettyd".into(),
    }
}

/// Variables the service is started with: what launchd and systemd do not
/// give a service (`SHELL`, the user's `PATH` for pane shells' tools), and
/// the server's own directories when set (tests, a second server).
const PINNED: [&str; 14] = [
    "SHELL",
    "PATH",
    "LANG",
    "ZETTY_SERVER_DIR",
    "ZETTY_STATE_DIR",
    "ZETTY_CLONES_DIR",
    "ZETTY_PROBE_SECS",
    // A test copy's app home (`sessions::app_home`): launchd gives HOME.
    "ZETTY_APP_HOME",
    // The config file zettyd reads, and the app's support folder, when
    // not the usual ones (a test copy's).
    "ZETTY_CONFIG_FILE",
    "ZETTY_APP_SUPPORT_DIR",
    // The node's: a test copy's own auth key file and ports, and its name.
    "ZETTY_TAILSCALE_AUTH_KEY_FILE",
    "ZETTY_REMOTE_PORT",
    "ZETTY_SERVER_PORT",
    "ZETTY_TAILNET_NAME",
];

fn pinned_env() -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = PINNED
        .iter()
        .filter_map(|k| {
            std::env::var(k)
                .ok()
                .filter(|v| !v.is_empty())
                .map(|v| ((*k).to_owned(), v))
        })
        .collect();
    if !env.iter().any(|(k, _)| k == "SHELL")
        && let Some(shell) = crate::sessions::passwd_shell()
    {
        env.insert(0, ("SHELL".into(), shell));
    }
    env
}

fn user_name() -> Option<String> {
    if let Ok(u) = std::env::var("USER")
        && !u.is_empty()
    {
        return Some(u);
    }
    // SAFETY: as in `sessions::passwd_shell`.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() || (*pw).pw_name.is_null() {
            return None;
        }
        Some(
            std::ffi::CStr::from_ptr((*pw).pw_name)
                .to_string_lossy()
                .into_owned(),
        )
    }
}

fn home() -> io::Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

/// Where the unit file goes.
pub fn unit_path() -> io::Result<PathBuf> {
    if cfg!(target_os = "macos") {
        Ok(home()?
            .join("Library/LaunchAgents")
            .join(format!("{}.plist", label())))
    } else {
        let config = match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            Some(c) => PathBuf::from(c),
            None => home()?.join(".config"),
        };
        Ok(config
            .join("systemd/user")
            .join(format!("{}.service", label())))
    }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The LaunchAgent for `bin`'s zettyd and holder.
pub fn plist(label: &str, bin: &Path, env: &[(String, String)], log: &Path) -> String {
    let arg = |p: &Path| format!("    <string>{}</string>\n", xml(&p.to_string_lossy()));
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    let _ = write!(
        out,
        "  <key>Label</key>\n  <string>{}</string>\n",
        xml(label)
    );
    out.push_str("  <key>ProgramArguments</key>\n  <array>\n");
    out.push_str(&arg(&bin.join("zettyd")));
    out.push_str("    <string>serve</string>\n    <string>--holder</string>\n");
    out.push_str(&arg(&bin.join("zetty-holder")));
    out.push_str("  </array>\n");
    out.push_str("  <key>EnvironmentVariables</key>\n  <dict>\n");
    for (k, v) in env {
        let _ = write!(
            out,
            "    <key>{}</key>\n    <string>{}</string>\n",
            xml(k),
            xml(v)
        );
    }
    out.push_str("  </dict>\n");
    out.push_str(
        "  <key>RunAtLoad</key>\n  <true/>\n\
         <key>KeepAlive</key>\n  <true/>\n\
         <key>AbandonProcessGroup</key>\n  <true/>\n\
         <key>ProcessType</key>\n  <string>Interactive</string>\n",
    );
    let log = xml(&log.to_string_lossy());
    let _ = write!(
        out,
        "  <key>StandardOutPath</key>\n  <string>{log}</string>\n  <key>StandardErrorPath</key>\n  <string>{log}</string>\n"
    );
    out.push_str("</dict>\n</plist>\n");
    out
}

/// A word of a systemd command line or `Environment=` value: quoted, with
/// `\`, `"` and the `%` specifier escaped.
fn sd_quote(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    )
}

/// The systemd user unit for `bin`'s zettyd and holder.
pub fn systemd_unit(bin: &Path, env: &[(String, String)], log: &Path) -> String {
    let mut out =
        String::from("[Unit]\nDescription=Zetty session server\n\n[Service]\nType=simple\n");
    let _ = writeln!(
        out,
        "ExecStart={} serve --holder {}",
        sd_quote(&bin.join("zettyd").to_string_lossy()),
        sd_quote(&bin.join("zetty-holder").to_string_lossy())
    );
    for (k, v) in env {
        let _ = writeln!(out, "Environment={}", sd_quote(&format!("{k}={v}")));
    }
    // A path, not a quoted word, but `%` is still a specifier there.
    let log = log.to_string_lossy().replace('%', "%%");
    let _ = writeln!(
        out,
        "StandardOutput=append:{log}\nStandardError=append:{log}"
    );
    out.push_str(
        "Restart=always\nRestartSec=1\n\
         # Only the supervisor: holders keep running across a restart.\n\
         KillMode=process\n\n[Install]\nWantedBy=default.target\n",
    );
    out
}

/// A system tool, or the stand-in a test names in `var`.
fn tool(var: &str, default: &str) -> String {
    std::env::var(var)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

/// Runs a tool; its own words on failure.
fn run(var: &str, default: &str, args: &[&str]) -> Result<String, String> {
    let program = tool(var, default);
    let out = Command::new(&program)
        .args(args)
        .output()
        .map_err(|e| format!("could not run {program}: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(text)
    } else {
        Err(format!(
            "{program} {} failed ({}): {}",
            args.join(" "),
            out.status,
            text.trim()
        ))
    }
}

fn launchctl(args: &[&str]) -> Result<String, String> {
    run("ZETTY_LAUNCHCTL", "launchctl", args)
}

/// How long a refused bootstrap is tried again.
const BOOTSTRAP_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Loads the LaunchAgent. Right after a bootout launchd may still be taking
/// the old job out, and refuses a bootstrap meanwhile ("5: Input/output
/// error"), so a refusal is tried again for a few seconds.
fn bootstrap(plist: &Path) -> Result<String, String> {
    let deadline = std::time::Instant::now() + BOOTSTRAP_WAIT;
    loop {
        match launchctl(&["bootstrap", &domain(), &plist.to_string_lossy()]) {
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            done => return done,
        }
    }
}

fn systemctl(args: &[&str]) -> Result<String, String> {
    let mut all = vec!["--user"];
    all.extend_from_slice(args);
    run("ZETTY_SYSTEMCTL", "systemctl", &all)
}

fn uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

fn domain() -> String {
    format!("gui/{}", uid())
}

fn write_unit(path: &Path, text: &str) -> Result<(), String> {
    let dir = path.parent().ok_or("the unit has no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// `service install`: writes the unit for `bin`'s binaries and, unless
/// `start` is false, loads and starts it. Run again, it rewrites the unit
/// and restarts the supervisor (never the holders).
pub fn install(bin: &Path, start: bool) -> Result<String, String> {
    for exe in ["zettyd", "zetty-holder"] {
        if !bin.join(exe).is_file() {
            return Err(format!("no {exe} in {}", bin.display()));
        }
    }
    let state = StateDirs::resolve().map_err(|e| e.to_string())?;
    let log = state.root.join("zettyd.log");
    let env = pinned_env();
    let path = unit_path().map_err(|e| e.to_string())?;
    let label = label();
    if cfg!(target_os = "macos") {
        write_unit(&path, &plist(&label, bin, &env, &log))?;
        if start {
            let service = format!("{}/{label}", domain());
            // Not loaded yet is fine; a loaded one is replaced.
            let _ = launchctl(&["bootout", &service]);
            launchctl(&["enable", &service])?;
            bootstrap(&path)?;
        }
    } else {
        write_unit(&path, &systemd_unit(bin, &env, &log))?;
        systemctl(&["daemon-reload"])?;
        let unit = format!("{label}.service");
        if start {
            systemctl(&["enable", &unit])?;
            systemctl(&["restart", &unit])?;
        } else {
            systemctl(&["enable", &unit])?;
        }
        let user = user_name().ok_or("cannot tell who this user is")?;
        run("ZETTY_LOGINCTL", "loginctl", &["enable-linger", &user])?;
    }
    Ok(format!(
        "installed {}{}",
        path.display(),
        if start { " and started it" } else { "" }
    ))
}

/// `service uninstall`: stops the supervisor and removes the unit; holders
/// keep running until their programs end. Lingering stays on (other user
/// services may need it).
pub fn uninstall() -> Result<String, String> {
    let path = unit_path().map_err(|e| e.to_string())?;
    let label = label();
    let stopped = if cfg!(target_os = "macos") {
        launchctl(&["bootout", &format!("{}/{label}", domain())])
    } else {
        systemctl(&["disable", "--now", &format!("{label}.service")])
    };
    // A refusal for a service that isn't loaded is no failure; one that
    // leaves zettyd running is, and the unit stays for the next try.
    if let Err(e) = stopped
        && is_running()
    {
        return Err(format!(
            "zettyd is still running; it could not be stopped: {e}"
        ));
    }
    let existed = path.exists();
    if existed {
        std::fs::remove_file(&path)
            .map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
    }
    if !cfg!(target_os = "macos") {
        systemctl(&["daemon-reload"])?;
    }
    Ok(if existed {
        format!("removed {}", path.display())
    } else {
        "not installed".to_owned()
    })
}

/// `service restart`: a new supervisor; the holders stay.
pub fn restart() -> Result<String, String> {
    let label = label();
    if cfg!(target_os = "macos") {
        launchctl(&["kickstart", "-k", &format!("{}/{label}", domain())])?;
    } else {
        systemctl(&["restart", &format!("{label}.service")])?;
    }
    Ok("restarted".to_owned())
}

/// Whether the service's supervisor is running now (systemd: active, not
/// restarting after a crash).
pub fn is_running() -> bool {
    let label = label();
    if cfg!(target_os = "macos") {
        launchctl(&["print", &format!("{}/{label}", domain())])
            .is_ok_and(|text| text.contains("state = running"))
    } else {
        systemctl(&["is-active", &format!("{label}.service")]).is_ok()
    }
}

/// `service status`: installed, loaded, running, in one line. The app reads
/// its endings (", running", "not loaded": `ServerService.upkeep`), pinned
/// by `status_ends_with_the_words_the_app_reads`.
pub fn status() -> Result<String, String> {
    let path = unit_path().map_err(|e| e.to_string())?;
    if !path.exists() {
        return Ok("not installed".to_owned());
    }
    let label = label();
    let state = if cfg!(target_os = "macos") {
        match launchctl(&["print", &format!("{}/{label}", domain())]) {
            Ok(text) if text.contains("state = running") => "running",
            Ok(_) => "loaded, not running",
            Err(_) => "not loaded",
        }
    } else {
        match systemctl(&["is-active", &format!("{label}.service")]) {
            Ok(_) => "running",
            Err(_) => "not running",
        }
    };
    Ok(format!("installed at {}, {state}", path.display()))
}

#[cfg(test)]
mod pinned_tests {
    use super::PINNED;

    #[test]
    fn the_plist_carries_the_network_variables() {
        for name in [
            "ZETTY_TAILSCALE_AUTH_KEY_FILE",
            "ZETTY_REMOTE_PORT",
            "ZETTY_SERVER_PORT",
            "ZETTY_TAILNET_NAME",
        ] {
            assert!(PINNED.contains(&name), "{name} is not passed on");
        }
    }

    // zettyd reads the config file the app edits: a test copy's (or one
    // the user moved) must reach the service too.
    #[test]
    fn the_service_pins_the_config_file() {
        assert!(PINNED.contains(&"ZETTY_CONFIG_FILE"));
        assert!(PINNED.contains(&"ZETTY_APP_SUPPORT_DIR"));
    }

    // launchd gives a test copy's zettyd the account's HOME; its app's
    // home must reach it some other way.
    #[test]
    fn the_plist_carries_the_apps_home() {
        assert!(PINNED.contains(&"ZETTY_APP_HOME"));
    }
}
