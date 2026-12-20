//! Inside the Zetty app (`<app>/Contents/Helpers/zetty-rs`, reached as
//! `zetty` while the app's `zetty-server` setting is on), zetty-rs hands
//! every call the app's own command serves to that command unchanged, and
//! runs only what it adds: its own verbs, and calls to another server.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::client::{CliError, EXIT_NO_SERVER};

/// The verbs only zetty-rs has; every other call is the app's. `hook` is
/// the hidden verb the hooks `hooks install` writes run (as this binary).
const OWN_VERBS: [&str; 7] = [
    "session",
    "hook",
    "servers",
    "permissions",
    "hooks",
    "import-project",
    "export-project",
];

/// Whether the call is the app's command's: local (no `--server`, anywhere
/// before a `--`, and `ZETTY_SERVER` unset or `local`) and not one of
/// zetty-rs's own verbs. No verb (`zetty`, `--help`, `-V`) is the app's.
pub fn app_route(args: &[OsString], zetty_server: Option<&str>) -> bool {
    // Read as `Target::parse` reads it, or the two disagree on " local".
    if zetty_server.is_some_and(|s| !s.trim().is_empty() && s.trim() != "local") {
        return false;
    }
    let args: Vec<&str> = args
        .iter()
        .map(|a| a.to_str().unwrap_or(""))
        .take_while(|a| *a != "--")
        .collect();
    if args
        .iter()
        .any(|a| *a == "--server" || a.starts_with("--server="))
    {
        return false;
    }
    match args.iter().find(|a| !a.starts_with('-')) {
        Some(verb) => !OWN_VERBS.contains(verb),
        None => true,
    }
}

/// The app's own executable beside a zetty-rs bundled in it:
/// `<x>.app/Contents/Helpers/zetty-rs` → `<x>.app/Contents/MacOS/zetty`.
pub fn app_binary(own_exe: &Path) -> Option<PathBuf> {
    let helpers = own_exe.parent()?;
    let contents = helpers.parent()?;
    let bundle = contents.parent()?;
    let bundled = helpers.file_name()? == "Helpers"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == "app";
    bundled.then(|| contents.join("MacOS/zetty"))
}

/// Runs the app's command in place of this process when the call is the
/// app's; returns only when zetty-rs should run it, or with why it cannot.
pub fn hand_to_app() -> Result<(), CliError> {
    let Some(app) = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .ok()
        .and_then(|exe| app_binary(&exe))
    else {
        return Ok(());
    };
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let server = std::env::var("ZETTY_SERVER").ok();
    if !app_route(&args, server.as_deref()) {
        return Ok(());
    }
    // `exec` returns only on failure: same tty, exit code and signals.
    let failure = Command::new(&app).args(&args).exec();
    Err(CliError::new(
        EXIT_NO_SERVER,
        format!(
            "cannot run the Zetty app's command at {}: {failure}",
            app.display()
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(args: &[&str], server: Option<&str>) -> bool {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        app_route(&args, server)
    }

    #[test]
    fn the_apps_verbs_go_to_the_app() {
        for args in [
            &["status"][..],
            &["zmx", "list"],
            &[],
            &["--help"],
            &["-V"],
            &["send", "--pane", "ab", "x"],
        ] {
            assert!(route(args, None), "{args:?}");
        }
        assert!(route(&["status"], Some("local")));
        // As `Target::parse` reads it: blanks around it, or only blanks.
        assert!(route(&["status"], Some(" local\n")));
        assert!(route(&["status"], Some("  ")));
        assert!(!route(&["status"], Some(" beam ")));
    }

    #[test]
    fn its_own_verbs_and_other_servers_stay_with_it() {
        for args in [
            &["session", "list"][..],
            &["servers"],
            &["permissions"],
            &["hooks", "status"],
            // Hooks `hooks install` writes run the bundled zetty-rs itself.
            &["hook", "claude", "idle"],
            &["hook", "codex", "{}"],
            &["import-project", "f"],
            &["export-project", "p"],
            &["--server", "beam", "status"],
            &["--server=beam", "status"],
        ] {
            assert!(!route(args, None), "{args:?}");
        }
        assert!(!route(&["status"], Some("beam")));
    }

    #[test]
    fn the_app_is_found_beside_a_bundled_zetty_rs_only() {
        assert_eq!(
            app_binary(Path::new(
                "/Applications/zetty.app/Contents/Helpers/zetty-rs"
            )),
            Some(PathBuf::from(
                "/Applications/zetty.app/Contents/MacOS/zetty"
            ))
        );
        assert_eq!(app_binary(Path::new("/x/target/debug/zetty-rs")), None);
        assert_eq!(app_binary(Path::new("/x/Helpers/zetty-rs")), None);
    }
}
