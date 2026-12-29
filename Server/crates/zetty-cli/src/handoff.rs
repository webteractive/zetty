//! Inside the Zetty app (`<app>/Contents/Helpers/zetty-rs`, reached as
//! `zetty` while the app's `zetty-server` setting is on), zetty-rs hands
//! every call the app's own command serves to that command unchanged, and
//! runs only what it adds: its own verbs, and calls to another server.
//! The agent verbs go by where their pane or project lives (`route`): one
//! zettyd holds stays with zetty-rs, app or no app.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use zetty_model::Workspace;
use zetty_proto::Msg;

use crate::client::{CliError, EXIT_NO_SERVER};

/// The verbs only zetty-rs has; every other call is the app's. `hook` is
/// the hidden verb the hooks `hooks install` writes run (as this binary).
pub const OWN_VERBS: [&str; 7] = [
    "session",
    "hook",
    "servers",
    "permissions",
    "hooks",
    "import-project",
    "export-project",
];

/// The verbs that act on an agent's pane or project: zettyd runs them for
/// the panes it holds.
pub const AGENT_VERBS: [&str; 6] = [
    "handoff",
    "restart-agent",
    "hibernate",
    "wake",
    "scratch",
    "scratch-clear",
];

/// How long routing waits for the local zettyd before handing the verb to
/// the app.
const ROUTE_WITHIN: Duration = Duration::from_secs(1);

/// The flags of the agent verbs that take the next argument as their value.
const VALUE_FLAGS: [&str; 5] = ["--pane", "--cwd", "--handoff", "--self", "--to"];

/// Who runs a local call inside the app bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// zetty-rs, against the local zettyd.
    Server,
    /// The app's own command.
    App,
    /// zetty-rs's own verb.
    Own,
}

/// What the local zettyd holds, read once for routing.
pub struct ServerView {
    pub workspace: Workspace,
    /// Whether a Zetty app is attached to it.
    pub app: bool,
    /// `$ZETTY_PANE`: the pane the call was typed in.
    pub here: Option<String>,
}

/// Who runs `verb` with `args` (the arguments after it). An agent verb is
/// zettyd's when its pane (`--pane`, `--cwd`, else the pane it was typed
/// in) or its project (named first) is one zettyd holds, every pane of it
/// on this server; the scratch verbs are zettyd's while no app is
/// attached. Anything else, or zettyd unreachable (`server` None), is the
/// app's.
pub fn route(verb: &str, args: &[String], server: Option<&ServerView>) -> Route {
    if OWN_VERBS.contains(&verb) {
        return Route::Own;
    }
    let Some(view) = server.filter(|_| AGENT_VERBS.contains(&verb)) else {
        return Route::App;
    };
    let held = match verb {
        "scratch" | "scratch-clear" => !view.app,
        "handoff" | "restart-agent" => crate::panes::resolve(
            &view.workspace,
            flag_value(args, "--pane"),
            flag_value(args, "--cwd"),
            view.here.as_deref(),
        )
        .is_ok_and(|p| p.elsewhere.is_none()),
        _ => first_positional(args)
            .and_then(|name| crate::layout::by_name(&view.workspace, name).ok().flatten())
            .is_some_and(|p| {
                p.tabs
                    .iter()
                    .flat_map(|t| t.root.panes())
                    .all(|q| q.elsewhere.is_none())
            }),
    };
    if held { Route::Server } else { Route::App }
}

/// The value of `--flag V` or `--flag=V`, before any `--`.
fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let mut it = args.iter().take_while(|a| *a != "--");
    while let Some(a) = it.next() {
        if a == flag {
            return it.next().map(String::as_str);
        }
        if let Some(v) = a.strip_prefix(flag).and_then(|r| r.strip_prefix('=')) {
            return Some(v);
        }
    }
    None
}

/// The first argument that is neither a flag nor a flag's value.
fn first_positional(args: &[String]) -> Option<&str> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            return it.next().map(String::as_str);
        }
        if VALUE_FLAGS.contains(&a.as_str()) {
            it.next();
        } else if !a.starts_with('-') {
            return Some(a);
        }
    }
    None
}

/// The local zettyd's workspace and whether an app is attached, within
/// `ROUTE_WITHIN`; None when it cannot be read.
pub fn local_view() -> Option<ServerView> {
    let dirs = zettyd::dirs::ServerDirs::resolve().ok()?;
    let mut c = zetty_proto::client::Conn::connect_within(
        &dirs.socket,
        crate::client::CLIENT,
        ROUTE_WITHIN,
    )
    .ok()?;
    let workspace = match c.request(Msg::GetWorkspace).ok()? {
        Msg::WorkspaceState { workspace } => serde_json::from_value(workspace).ok()?,
        _ => return None,
    };
    let app = matches!(
        c.request(Msg::GetSettings),
        Ok(Msg::Settings { app: true, .. })
    );
    Some(ServerView {
        workspace,
        app,
        here: std::env::var("ZETTY_PANE").ok(),
    })
}

/// Whether the call is the app's command's: local (no `--server`, anywhere
/// before a `--`, and `ZETTY_SERVER` unset or `local`) and not one of
/// zetty-rs's own verbs. No verb (`zetty`, `--help`, `-V`) is the app's.
pub fn app_route(
    args: &[OsString],
    zetty_server: Option<&str>,
    app_running: &dyn Fn() -> bool,
) -> bool {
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
        // `config` edits the file itself with no app to carry it.
        Some(&"config") => app_running(),
        Some(verb) => !OWN_VERBS.contains(verb),
        None => true,
    }
}

/// Whether the Zetty app's control socket (`~/.zetty/zetty.sock`) takes a
/// connection: the app is running.
pub fn app_answers() -> bool {
    let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) else {
        return false;
    };
    std::os::unix::net::UnixStream::connect(Path::new(&home).join(".zetty/zetty.sock")).is_ok()
}

/// Whether a Zetty app is attached to the server `sup` talks to.
pub fn app_attached(sup: &mut zettyd::client::Conn) -> bool {
    matches!(
        sup.request(Msg::GetSettings),
        Ok(Msg::Settings { app: true, .. })
    )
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

/// Whether the call asks for the top-level help: `-h` or `--help` with no
/// verb before a `--`.
pub fn top_level_help(args: &[OsString]) -> bool {
    let args: Vec<&str> = args
        .iter()
        .map(|a| a.to_str().unwrap_or(""))
        .take_while(|a| *a != "--")
        .collect();
    args.iter().all(|a| a.starts_with('-')) && args.iter().any(|a| *a == "-h" || *a == "--help")
}

/// Runs the app's command in place of this process when the call is the
/// app's; returns None when zetty-rs should run it, the exit code when it
/// is done (the top-level help: the app's, then `own_help`, zetty-rs's own
/// verbs, which the app's command does not know of), or why it cannot.
pub fn hand_to_app(own_help: impl FnOnce() -> String) -> Result<Option<u8>, CliError> {
    let Some(app) = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .ok()
        .and_then(|exe| app_binary(&exe))
    else {
        return Ok(None);
    };
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let server = std::env::var("ZETTY_SERVER").ok();
    if !app_route(&args, server.as_deref(), &app_answers) {
        return Ok(None);
    }
    // An agent verb for what zettyd holds stays here.
    let words: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if let Some(at) = words
        .iter()
        .take_while(|a| *a != "--")
        .position(|a| !a.starts_with('-'))
        && AGENT_VERBS.contains(&words[at].as_str())
        && route(&words[at], &words[at + 1..], local_view().as_ref()) == Route::Server
    {
        return Ok(None);
    }
    let cannot = |failure: std::io::Error| {
        CliError::new(
            EXIT_NO_SERVER,
            format!(
                "cannot run the Zetty app's command at {}: {failure}",
                app.display()
            ),
        )
    };
    if top_level_help(&args) {
        let status = Command::new(&app).args(&args).status().map_err(cannot)?;
        print!("{}", own_help());
        let code = status.code().unwrap_or(1);
        return Ok(Some(u8::try_from(code).unwrap_or(1)));
    }
    // `exec` returns only on failure: same tty, exit code and signals.
    Err(cannot(Command::new(&app).args(&args).exec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps(args: &[&str], server: Option<&str>) -> bool {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        app_route(&args, server, &|| true)
    }

    #[test]
    fn config_goes_to_the_app_only_while_it_runs() {
        let args: Vec<OsString> = ["config", "list"].iter().map(OsString::from).collect();
        assert!(app_route(&args, None, &|| true));
        assert!(!app_route(&args, None, &|| false));
        // Every other verb is the app's whether or not it answers.
        let status: Vec<OsString> = vec!["status".into()];
        assert!(app_route(&status, None, &|| false));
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
            assert!(apps(args, None), "{args:?}");
        }
        assert!(apps(&["status"], Some("local")));
        // As `Target::parse` reads it: blanks around it, or only blanks.
        assert!(apps(&["status"], Some(" local\n")));
        assert!(apps(&["status"], Some("  ")));
        assert!(!apps(&["status"], Some(" beam ")));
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
            assert!(!apps(args, None), "{args:?}");
        }
        assert!(!apps(&["status"], Some("beam")));
    }

    /// A server with project "api" (one pane it holds) and project "web"
    /// (one pane in zmx); with the ids of their panes.
    fn view(app: bool, here_api: bool) -> (ServerView, String, String) {
        use zetty_model::{Edit, Elsewhere, Node, Owner};
        let mut ws = Workspace::default();
        let mut pane_of = |name: &str| {
            let p = ws
                .apply(Edit::NewProject {
                    name: name.into(),
                    root: "/tmp".into(),
                    preserve: true,
                    clone_source: None,
                })
                .unwrap()
                .project
                .unwrap();
            ws.apply(Edit::NewTab {
                project: p,
                cwd: "/tmp".into(),
                owner: Owner::Server,
                account: None,
            })
            .unwrap()
            .created[0]
                .id
                .to_string()
        };
        let api = pane_of("api");
        let web = pane_of("web");
        if let Node::Pane(p) = &mut ws.projects[1].tabs[0].root {
            p.elsewhere = Some(Elsewhere::Zmx {
                session: "zetty-x".into(),
                binary: "zmx".into(),
            });
        }
        let view = ServerView {
            workspace: ws,
            app,
            here: here_api.then(|| api.clone()),
        };
        (view, api, web)
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn agent_verbs_follow_where_the_pane_or_project_lives() {
        let (v, api, web) = view(true, false);
        let r = |verb: &str, a: &[&str]| route(verb, &args(a), Some(&v));
        assert_eq!(r("restart-agent", &["--pane", &api[..4]]), Route::Server);
        let eq = format!("--pane={}", &api[..8]);
        assert_eq!(r("handoff", &[&eq, "--to", "x"]), Route::Server);
        assert_eq!(r("handoff", &["--pane", &web[..8]]), Route::App);
        assert_eq!(r("handoff", &["--pane", "ffffffff"]), Route::App);
        assert_eq!(r("hibernate", &["--self", &api[..8], "api"]), Route::Server);
        assert_eq!(r("wake", &["api", "--pane", &api[..8]]), Route::Server);
        assert_eq!(r("wake", &["web"]), Route::App);
        assert_eq!(r("wake", &["nope"]), Route::App);
        // The pane it was typed in.
        let (here, _, _) = view(true, true);
        assert_eq!(route("restart-agent", &[], Some(&here)), Route::Server);
        assert_eq!(route("restart-agent", &[], Some(&v)), Route::App);
    }

    #[test]
    fn scratch_is_the_apps_while_one_is_attached() {
        assert_eq!(
            route("scratch", &[], Some(&view(true, false).0)),
            Route::App
        );
        assert_eq!(
            route("scratch", &[], Some(&view(false, false).0)),
            Route::Server
        );
        assert_eq!(
            route("scratch-clear", &[], Some(&view(false, false).0)),
            Route::Server
        );
    }

    #[test]
    fn without_a_server_or_for_other_verbs_it_is_the_app() {
        assert_eq!(
            route("restart-agent", &args(&["--pane", "aaaa"]), None),
            Route::App
        );
        assert_eq!(
            route("status", &[], Some(&view(false, false).0)),
            Route::App
        );
        assert_eq!(route("session", &[], None), Route::Own);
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
