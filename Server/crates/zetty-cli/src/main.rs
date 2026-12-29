//! zetty-rs: talk to Zetty's session server (zettyd). Renamed `zetty` when
//! the app switches over to the server.

/// `print!` that ends the command quietly once stdout's reader has gone
/// (`zetty-rs capture | head`), where `print!` would panic.
macro_rules! out {
    ($($arg:tt)*) => {
        $crate::output::write_stdout(format_args!($($arg)*))
    };
}

/// `println!`, as `out!`.
macro_rules! outln {
    () => {
        $crate::output::write_stdout(format_args!("\n"))
    };
    ($($arg:tt)*) => {
        $crate::output::write_stdout(format_args!("{}\n", format_args!($($arg)*)))
    };
}

mod agent_verbs;
mod attach;
mod client;
mod clones;
mod drive;
mod handoff;
mod hooks;
mod layout;
mod local_config;
mod output;
mod panes;
mod status;
mod switch;
mod window;

use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use zetty_proto::{CreateSession, Frame, Msg};

use client::{CliError, EXIT_ERROR, request, unexpected};

#[derive(Parser)]
#[command(
    name = "zetty-rs",
    version = zetty_proto::VERSION,
    about = "Start, list and attach to sessions kept by Zetty's session server (zettyd).",
    after_help = "Exit codes: 0 ok, 1 error, 2 not found (no such session, pane, project or folder) or wrong arguments (a window verb's too, as the app's zetty says), 3 zettyd not running or not reachable.\nZETTY_SERVER_DIR picks another server directory; ZETTY_SERVER another server."
)]
struct Cli {
    /// The server to talk to: ssh:<host> (through `zettyd relay` there), a
    /// tailnet peer's name or address, or local (default: $ZETTY_SERVER, else local)
    #[arg(long, global = true, value_name = "TARGET")]
    server: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Raw sessions, by name, below the workspace: list, start, attach, type
    /// into, capture and end them
    Session {
        #[command(subcommand)]
        verb: SessionVerb,
    },
    /// Report an agent's hook to the server, for the pane it runs in. Run by
    /// the harness, with its hook payload on stdin; always succeeds.
    #[command(hide = true)]
    Hook {
        harness: String,
        /// The state (`claude idle`), or for Codex the program to chain and
        /// Codex's JSON (`codex [<program> <args>…] <json>`)
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        rest: Vec<String>,
    },
    /// Install, remove or check the agent hooks in Claude Code's settings
    Hooks {
        #[command(subcommand)]
        action: HooksAction,
        /// Claude Code's config folder (default: $CLAUDE_CONFIG_DIR, else ~/.claude)
        #[arg(long, global = true)]
        claude_dir: Option<std::path::PathBuf>,
    },
    /// Open a tab in a project (default: this pane's, else the only one);
    /// prints its pane's id
    NewTab {
        #[arg(long)]
        project: Option<String>,
        /// The agent account its sessions run under
        #[arg(long)]
        account: Option<String>,
        /// Show it in the attached app
        #[arg(long)]
        focus: bool,
    },
    /// Split a pane, side by side (stacked with --horizontal); prints the
    /// new pane's id
    Split {
        #[command(flatten)]
        target: drive::PaneArgs,
        /// One above the other
        #[arg(long, conflicts_with = "vertical")]
        horizontal: bool,
        /// Side by side (the default)
        #[arg(long)]
        vertical: bool,
        /// The agent account the new pane runs under (default: the split pane's)
        #[arg(long)]
        account: Option<String>,
        /// Show it in the attached app
        #[arg(long)]
        focus: bool,
    },
    /// Move a pane out of its split into a tab of its own
    Break {
        #[command(flatten)]
        target: drive::PaneArgs,
        /// Show it in the attached app
        #[arg(long)]
        focus: bool,
    },
    /// Add a folder as a project; prints its first pane's id
    AddProject {
        path: String,
        #[arg(long)]
        name: Option<String>,
        /// Show it in the attached app
        #[arg(long)]
        focus: bool,
    },
    /// Make a new folder (refusing one that exists) and add it as a project
    NewProject {
        path: String,
        #[arg(long)]
        name: Option<String>,
        /// Run git init in it
        #[arg(long)]
        git: bool,
        /// Show it in the attached app
        #[arg(long)]
        focus: bool,
    },
    /// Close a pane (or with --tab its whole tab), ending its session;
    /// refused while a program runs in it unless --force
    Close {
        #[command(flatten)]
        target: drive::PaneArgs,
        /// Close the pane's whole tab
        #[arg(long)]
        tab: bool,
        /// Close even panes that are running something
        #[arg(long)]
        force: bool,
    },
    /// Remove a project and end its sessions (its folder stays, except a
    /// clone's); refused while a program runs in one of its panes unless
    /// --force
    RemoveProject {
        name: String,
        /// Remove it even when its panes are running something
        #[arg(long)]
        force: bool,
        /// Clones only: land the clone's branch in its source first
        #[arg(long, conflicts_with = "discard")]
        fetch: bool,
        /// Clones only: delete it without fetching (a clone with unsaved
        /// work needs one of the two)
        #[arg(long)]
        discard: bool,
    },
    /// Take a project from the app's format (one of workspace.json's
    /// projects, as a file) into this server, ids kept: for switching a
    /// project over
    ImportProject {
        file: std::path::PathBuf,
        /// Its panes still live in the app's zmx (this binary) until they
        /// next restart or hibernate
        #[arg(long, value_name = "BINARY")]
        zmx: Option<String>,
    },
    /// Print a project in the app's format: for switching it back
    ExportProject {
        name: String,
        /// Also take it out of this server's workspace (its sessions go on)
        #[arg(long)]
        release: bool,
    },
    /// Copy a project into a clone on its own git branch, under
    /// $ZETTY_CLONES_DIR or ~/.zetty/clones; prints its first pane
    Clone {
        /// The project to clone (default: this pane's, or the only one)
        #[arg(long)]
        project: Option<String>,
        /// The clone's name and branch (default: fork-1, fork-2, …)
        #[arg(long)]
        name: Option<String>,
        /// Switch the Zetty app to it
        #[arg(long)]
        focus: bool,
    },
    /// Show a file in the app's viewer (the Zetty app's; refused until one is attached)
    View {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Switch the app to a pane, tab or project (the Zetty app's; refused until one is attached)
    Focus {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Tile mode: attach, detach, split and the rest (the Zetty app's; refused until one is attached)
    Tiles {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Open the config file in an editor (the Zetty app's; refused until one is attached)
    Edit {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Reload the app's config (the Zetty app's; refused until one is attached)
    Reload {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// List, read, set or unset settings (the Zetty app's while it runs;
    /// with no app, the config file ~/.config/zetty/config itself, and a
    /// project's settings with --project; keys only the app can check are
    /// refused)
    Config {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Quit the app (the Zetty app's; refused until one is attached)
    Quit {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Make a sidebar Space (the Zetty app's; refused until one is attached)
    NewSpace {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Rename a Space (the Zetty app's; refused until one is attached)
    RenameSpace {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Remove a Space (the Zetty app's; refused until one is attached)
    RemoveSpace {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Move a project to a Space (the Zetty app's; refused until one is attached)
    MoveToSpace {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Open a throwaway terminal on the server and print its pane id. It
    /// ends at scratch-clear, or once it has sat 30 min with no view
    /// attached at its prompt
    Scratch {
        /// Show it in the attached Zetty app (ignored without one)
        #[arg(long)]
        focus: bool,
    },
    /// Close every scratch pane; refused while one runs something
    ScratchClear {
        /// Close them even while they run something
        #[arg(long)]
        force: bool,
    },
    /// Hand a pane's agent work to a fresh session in the same pane: its
    /// agent writes a brief to ~/.zetty/transfers/<pane>.md, quits, and a
    /// new session starts on it. Returns once it has started
    Handoff {
        #[command(flatten)]
        target: drive::PaneArgs,
        /// An account (handle, name or id), or claude / codex for that
        /// harness's default login. Default: the same login
        #[arg(long, value_name = "NAME")]
        to: Option<String>,
        /// Hand off even while the agent runs a turn (it is interrupted)
        #[arg(long)]
        force: bool,
        /// The pane's own agent is asking (Claude's /z-handoff): nothing is
        /// typed into it, and the prompt it must submit is printed
        #[arg(long = "self")]
        asking: bool,
        /// Stop a handoff still waiting on its brief
        #[arg(long, conflicts_with_all = ["to", "force", "asking", "brief_only"])]
        cancel: bool,
        /// Quit the agent once the brief is written and start nothing
        /// (another machine picks it up)
        #[arg(long)]
        brief_only: bool,
    },
    /// Move this Mac's zmx panes onto Zetty's server (the Zetty app's; refused until one is attached)
    Migrate {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Move a project's work to another Mac (the Zetty app's): `move
    /// <project> --to <mac> [--dry-run] [--force] [--brief <file>]
    /// [--json]`, or `move --resume <project>`. Exits 3 when it may have
    /// moved
    Move {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Attach to a pane's session: --pane/--cwd, or MACHINE:PANE on
    /// another server (as --server MACHINE)
    Attach {
        /// PANE, or MACHINE:PANE
        #[arg(conflicts_with_all = ["pane", "cwd"])]
        target: Option<String>,
        #[command(flatten)]
        pane: drive::PaneArgs,
    },
    /// Other machines: list them, sign in to Tailscale, run a verb there
    Remote {
        #[command(subcommand)]
        verb: RemoteVerb,
    },
    /// Merge the clone's source into it; conflicts are left in the clone
    UpdateClone { name: String },
    /// Land a clone's work in its source: update the clone, then merge it
    /// there. Refused on a dirty source; a conflict is aborted
    MergeClone { name: String },
    /// Update the clone, then push its branch to origin for a pull request
    PushClone { name: String },
    /// Hibernate a project: each agent compacts its conversation into a
    /// handoff, then its sessions end and its layout stays. Wake resumes
    /// the agents from their handoffs
    Hibernate {
        name: String,
        /// Even when its panes are running something
        #[arg(long)]
        force: bool,
        /// End the sessions now, without handoffs
        #[arg(long)]
        no_handoff: bool,
        /// The pane asking, whose agent compacts its own conversation:
        /// prints `compact` (go ahead) or `none`
        #[arg(long = "self", value_name = "PANE")]
        asking: Option<String>,
        /// Stop a hibernate still writing its handoffs; the project stays
        /// awake
        #[arg(long, conflicts_with_all = ["force", "no_handoff", "asking"])]
        cancel: bool,
    },
    /// Wake a hibernated project, its agents back from their handoffs; a
    /// pane without one wakes as a shell. With --pane, the project wakes as
    /// that one pane, started from one waiting handoff, fresh or as a shell
    Wake {
        name: String,
        /// Start each agent afresh instead of resuming; with --pane, the
        /// harness to start (--fresh=claude or --fresh=codex)
        #[arg(long, conflicts_with = "shell", num_args = 0..=1, require_equals = true,
              default_missing_value = "", value_name = "HARNESS")]
        fresh: Option<String>,
        /// Start plain shells and forget the handoffs
        #[arg(long)]
        shell: bool,
        /// Wake the project as this one pane (its short id); the handoffs
        /// not picked keep waiting
        #[arg(long, value_name = "PANE")]
        pane: Option<String>,
        /// With --pane: the pane whose waiting handoff it starts from
        #[arg(long, value_name = "PANE", conflicts_with_all = ["fresh", "shell"])]
        handoff: Option<String>,
    },
    /// Quit a pane's agent and resume the same conversation. Returns once it
    /// has started; refused while it runs a turn unless --force, which also
    /// discards a draft in its box
    RestartAgent {
        #[command(flatten)]
        target: drive::PaneArgs,
        #[arg(long)]
        force: bool,
    },
    /// Show the macOS grants pane programs get (the server's holder
    /// identity), or ask for one
    Permissions {
        /// Ask for a grant: full_disk, accessibility or screen_recording
        /// (may show macOS's prompt)
        #[arg(long, value_name = "KIND")]
        request: Option<String>,
        /// Print the report as JSON for scripts
        #[arg(long)]
        json: bool,
    },
    /// List this server's agent accounts
    Accounts {
        /// Print {"accounts":[...]} for scripts
        #[arg(long)]
        json: bool,
    },
    /// Run an account's agent here, with its own login (this machine only)
    Run {
        account: String,
        /// Passed to the agent
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Type into a pane: the text, then each --key, then Enter with
    /// --enter. A hibernated pane's project is woken first.
    Send {
        #[command(flatten)]
        target: drive::PaneArgs,
        /// A key to press after the text: Enter, Escape, Tab, BTab, Up,
        /// Down, Left, Right, Home, End, PageUp, PageDown, Delete, BSpace,
        /// Space, C-a … C-z (repeatable)
        #[arg(long = "key", value_name = "KEY")]
        keys: Vec<String>,
        /// Then press Enter
        #[arg(long, short = 'e')]
        enter: bool,
        /// The text, its words joined by spaces
        text: Vec<String>,
    },
    /// Print a pane's scrollback and screen
    Capture {
        #[command(flatten)]
        target: drive::PaneArgs,
        /// Only the last N lines
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        lines: Option<u64>,
    },
    /// Show projects, tabs and panes: each pane's short id, whether it is
    /// live, the program in front, its agent's state and its folder
    Status {
        /// Print the app's StatusSnapshot JSON for scripts
        #[arg(long)]
        json: bool,
    },
    /// List this server and the Zettys on its tailnet
    Servers {
        /// Print {"servers":[...]} for scripts
        #[arg(long)]
        json: bool,
    },
    /// Print the version
    Version,
}

#[derive(Subcommand)]
enum RemoteVerb {
    /// This server and the Zettys on its tailnet (as `servers`)
    List {
        #[arg(long)]
        json: bool,
    },
    /// Sign this machine's server in to Tailscale
    SignIn,
    /// Run a verb on another machine's server (as --server MACHINE VERB …)
    Run {
        machine: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        verb: Vec<String>,
    },
}

#[derive(Subcommand)]
enum SessionVerb {
    /// List the sessions
    List {
        /// Print {"sessions":[...]} for scripts
        #[arg(long)]
        json: bool,
    },
    /// Start a session, running COMMAND (default: your login shell)
    New {
        /// The session's name (default: s-<8 hex>)
        #[arg(long)]
        name: Option<String>,
        /// Where it starts (default: the current directory, or your home
        /// on another machine's server; a relative path is taken from the
        /// current directory)
        #[arg(long)]
        cwd: Option<String>,
        /// COLSxROWS (default: this terminal's size, else 80x24)
        #[arg(long, value_parser = parse_size)]
        size: Option<(u16, u16)>,
        /// Print the session's details as JSON instead of its name
        #[arg(long)]
        json: bool,
        /// The program and its arguments, after --
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Make this terminal the session's until it ends (no detach key)
    ///
    /// The session takes the smallest size among the terminals attached and
    /// shown. Writing ESC _ zetty-hidden ESC \ into this attach's input marks
    /// it hidden (it stops sizing the session); ESC _ zetty-shown ESC \, shown
    /// again. Neither reaches the program.
    Attach { name: String },
    /// Type TEXT into a session
    Send {
        name: String,
        text: String,
        /// Then press Enter, as a separate keystroke
        #[arg(long)]
        enter: bool,
    },
    /// Print a session's screen and scrollback
    Capture {
        name: String,
        /// Keep colours and styles as VT sequences
        #[arg(long)]
        vt: bool,
    },
    /// End a session: hang up its program, then kill its process group after 3 s
    Kill { name: String },
}

#[derive(Subcommand)]
enum HooksAction {
    /// Add the hooks, keeping every other setting and hook
    Install,
    /// Remove only these hooks
    Uninstall,
    /// Say whether they are installed
    Status,
}

fn parse_size(s: &str) -> Result<(u16, u16), String> {
    let (c, r) = s.split_once('x').ok_or("use COLSxROWS, e.g. 120x40")?;
    let cols: u16 = c.parse().map_err(|_| format!("bad column count {c:?}"))?;
    let rows: u16 = r.parse().map_err(|_| format!("bad row count {r:?}"))?;
    if cols == 0 || rows == 0 {
        return Err("size must be at least 1x1".into());
    }
    Ok((cols, rows))
}

fn json<T: serde::Serialize>(v: &T) -> Result<String, CliError> {
    serde_json::to_string_pretty(v).map_err(|e| CliError::new(EXIT_ERROR, e.to_string()))
}

fn run(cmd: Command) -> Result<u8, CliError> {
    match cmd {
        Command::Version => outln!("zetty-rs {}", zetty_proto::VERSION),
        Command::Hook { harness, rest } => {
            return Ok(match (harness.as_str(), rest.as_slice()) {
                ("codex", _) => hooks::codex(&rest),
                (_, [state]) => hooks::report(&harness, state),
                // Never hold up a harness over a malformed hook line.
                _ => 0,
            });
        }
        Command::Hooks { action, claude_dir } => {
            return match action {
                HooksAction::Install => hooks::install(claude_dir),
                HooksAction::Uninstall => hooks::uninstall(claude_dir),
                HooksAction::Status => hooks::status(claude_dir),
            };
        }
        Command::NewTab {
            project,
            account,
            focus,
        } => made(
            layout::new_tab(project.as_deref(), account.as_deref())?,
            focus,
        ),
        Command::Split {
            target,
            horizontal,
            account,
            focus,
            ..
        } => made(
            layout::split(&target, horizontal, account.as_deref())?,
            focus,
        ),
        Command::Break { target, focus } => made(layout::break_pane(&target)?, focus),
        Command::AddProject { path, name, focus } => {
            made(layout::open_project(&path, name, false, false)?, focus)
        }
        Command::NewProject {
            path,
            name,
            git,
            focus,
        } => made(layout::open_project(&path, name, true, git)?, focus),
        Command::Close { target, tab, force } => layout::close(&target, tab, force)?,
        Command::RemoveProject {
            name,
            force,
            fetch,
            discard,
        } => layout::remove_project(&name, force, fetch, discard)?,
        Command::ImportProject { file, zmx } => {
            out!("{}", switch::import(&file, zmx.as_deref())?)
        }
        Command::ExportProject { name, release } => {
            out!("{}", switch::export(&name, release)?)
        }
        Command::Clone {
            project,
            name,
            focus,
        } => made(clones::clone(project.as_deref(), name)?, focus),
        Command::View { args } => app_verb("view", &args)?,
        Command::Focus { args } => app_verb("focus", &args)?,
        Command::Tiles { args } => app_verb("tiles", &args)?,
        Command::Edit { args } => app_verb("edit", &args)?,
        Command::Reload { args } => app_verb("reload", &args)?,
        Command::Config { args } => config(&args)?,
        Command::Quit { args } => app_verb("quit", &args)?,
        Command::NewSpace { args } => app_verb("new-space", &args)?,
        Command::RenameSpace { args } => app_verb("rename-space", &args)?,
        Command::RemoveSpace { args } => app_verb("remove-space", &args)?,
        Command::MoveToSpace { args } => app_verb("move-to-space", &args)?,
        Command::Scratch { focus } => outln!("{}", scratch(focus)?),
        Command::ScratchClear { force } => {
            let mut sup = client::supervisor()?;
            match request(&mut sup, Msg::ScratchClear { force })? {
                Msg::Edited { .. } => outln!("cleared"),
                other => return Err(unexpected(&other)),
            }
        }
        Command::Handoff {
            target,
            to,
            force,
            asking,
            cancel,
            brief_only,
        } => outln!(
            "{}",
            agent_verbs::handoff(&target, to, asking, force, cancel, brief_only)?
        ),
        Command::Migrate { args } => app_verb("migrate", &args)?,
        Command::Move { args } => app_verb("move", &args)?,
        Command::Attach { target, pane } => {
            let args = match target {
                // MACHINE:PANE was handled in main: only PANE is left.
                Some(t) => drive::PaneArgs {
                    pane: Some(t.rsplit(':').next().unwrap_or(&t).to_owned()),
                    cwd: None,
                },
                None => pane,
            };
            return window::attach(&args);
        }
        Command::Remote {
            verb: RemoteVerb::List { json: as_json },
        } => return run(Command::Servers { json: as_json }),
        Command::Remote {
            verb: RemoteVerb::SignIn,
        } => outln!("{}", window::sign_in()?),
        Command::Remote {
            verb: RemoteVerb::Run { .. },
        } => unreachable!("remote run is handled in main"),
        Command::UpdateClone { name } => outln!("{}", clones::sync(&name, "update")?),
        Command::MergeClone { name } => outln!("{}", clones::sync(&name, "merge")?),
        Command::PushClone { name } => outln!("{}", clones::sync(&name, "push")?),
        Command::Hibernate {
            name,
            force,
            no_handoff,
            asking,
            cancel,
        } => out!(
            "{}",
            agent_verbs::hibernate(
                &name,
                &agent_verbs::HibernateArgs {
                    force,
                    no_handoff,
                    asking: asking.as_deref(),
                    cancel,
                },
            )?
        ),
        Command::Wake {
            name,
            fresh,
            shell,
            pane,
            handoff,
        } => outln!(
            "{}",
            agent_verbs::wake(
                &name,
                &agent_verbs::WakeArgs {
                    fresh: fresh.as_deref(),
                    shell,
                    pane: pane.as_deref(),
                    handoff: handoff.as_deref(),
                },
            )?
        ),
        Command::RestartAgent { target, force } => {
            outln!("{}", agent_verbs::restart_agent(&target, force)?)
        }
        Command::Accounts { json: as_json } => out!("{}", agent_verbs::accounts(as_json)?),
        Command::Permissions {
            request: kind,
            json: as_json,
        } => out!("{}", agent_verbs::permissions(kind.as_deref(), as_json)?),
        Command::Run { account, args } => agent_verbs::run(&account, &args)?,
        Command::Send {
            target,
            keys,
            enter,
            text,
        } => drive::send(&target, &text, &keys, enter)?,
        Command::Capture { target, lines } => {
            out!("{}", drive::capture(&target, lines.map(|n| n as usize))?);
        }
        Command::Status { json: as_json } => {
            let mut sup = client::supervisor()?;
            let status = match request(&mut sup, Msg::GetStatus)? {
                Msg::Status { status } => status,
                other => return Err(unexpected(&other)),
            };
            if as_json {
                outln!("{}", json(&status)?);
            } else {
                for line in status::lines(&status) {
                    outln!("{line}");
                }
            }
        }
        Command::Servers { json: as_json } => {
            let mut sup = client::local()?;
            let peers = match request(&mut sup, Msg::Peers)? {
                Msg::PeerList { peers } => peers,
                other => return Err(unexpected(&other)),
            };
            if as_json {
                let mut servers = vec![serde_json::json!({"name": "local", "local": true})];
                servers.extend(peers);
                outln!("{}", json(&serde_json::json!({ "servers": servers }))?);
            } else {
                out!("{}", output::server_table(&peers));
            }
        }
        Command::Session { verb } => return session(verb),
    }
    Ok(0)
}

/// Prints the pane a verb made or moved, then asks the app to show it.
fn made((mut sup, pane): (zettyd::client::Conn, String), focus: bool) {
    outln!("{}", output::printable(&pane));
    if focus {
        layout::focus(&mut sup, &pane);
    }
}

/// `zetty-rs session …`: raw sessions by name.
fn session(verb: SessionVerb) -> Result<u8, CliError> {
    match verb {
        SessionVerb::List { json: as_json } => {
            let mut sup = client::supervisor()?;
            let sessions = match request(&mut sup, Msg::List)? {
                Msg::Sessions { sessions } => sessions,
                other => return Err(unexpected(&other)),
            };
            if as_json {
                outln!("{}", json(&serde_json::json!({ "sessions": sessions }))?);
            } else {
                out!("{}", output::session_table(&sessions));
            }
        }
        SessionVerb::New {
            name,
            cwd,
            size,
            json: as_json,
            command,
        } => {
            // The server starts the session from its own folder: a
            // relative path means this one's, which only this machine's
            // server can see.
            let cwd = match cwd {
                Some(c) if std::path::Path::new(&c).is_absolute() => c,
                Some(c) if client::is_local() => std::env::current_dir()?
                    .join(c)
                    .to_string_lossy()
                    .into_owned(),
                Some(c) => {
                    return Err(CliError::new(
                        EXIT_ERROR,
                        format!(
                            "--cwd {} is relative: give another machine's server an absolute path",
                            output::printable(&c)
                        ),
                    ));
                }
                None if client::is_local() => std::env::current_dir()?.display().to_string(),
                // Another machine's server: its home there (this folder may
                // not exist on it), as an empty folder asks.
                None => String::new(),
            };
            // Another machine's server picks its own login shell: this
            // one's `$SHELL` may not exist there.
            let command = if command.is_empty() && !client::is_local() {
                command
            } else if command.is_empty() {
                vec![
                    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()),
                    "-l".into(),
                ]
            } else {
                command
            };
            let (cols, rows) = size.or_else(attach::terminal_size).unwrap_or((80, 24));
            let mut sup = client::supervisor()?;
            let create = CreateSession {
                name,
                cwd,
                command,
                env: vec![],
                cols,
                rows,
            };
            match request(&mut sup, Msg::Create(create))? {
                Msg::Created(info) if as_json => outln!("{}", json(&info)?),
                Msg::Created(info) => outln!("{}", output::printable(&info.name)),
                other => return Err(unexpected(&other)),
            }
        }
        SessionVerb::Attach { name } => return attach::run(&name),
        SessionVerb::Send { name, text, enter } => {
            let mut conn = client::holder(&name)?;
            conn.send(&Frame::Input(text.into_bytes()))?;
            if enter {
                // A separate write: a program reading a paste would take a
                // "\r" in the same read as part of the text.
                std::thread::sleep(Duration::from_millis(50));
                conn.send(&Frame::Input(b"\r".to_vec()))?;
            }
        }
        SessionVerb::Capture { name, vt } => {
            let mut sup = client::supervisor()?;
            match request(
                &mut sup,
                Msg::To {
                    name,
                    msg: Box::new(Msg::Capture { vt }),
                },
            )? {
                Msg::Captured { text } => out!("{text}"),
                other => return Err(unexpected(&other)),
            }
        }
        SessionVerb::Kill { name } => {
            let mut sup = client::supervisor()?;
            match request(
                &mut sup,
                Msg::To {
                    name: name.clone(),
                    msg: Box::new(Msg::Kill),
                },
            )? {
                Msg::Exited { status } => outln!("Ended {name} (status {status})."),
                other => return Err(unexpected(&other)),
            }
        }
    }
    Ok(0)
}

/// The verbs only zetty-rs runs, for the end of the app's `zetty --help`.
fn own_verbs_help() -> String {
    use clap::CommandFactory;
    let cli = Cli::command();
    let mut text =
        String::from("\nAlso, from Zetty's server (zetty-rs; `zetty <verb> --help` for each):\n");
    for verb in cli.get_subcommands() {
        let name = verb.get_name();
        if handoff::OWN_VERBS.contains(&name) && !verb.is_hide_set() {
            let about = verb.get_about().map(|a| a.to_string()).unwrap_or_default();
            text.push_str(&format!("  {name:<16}{about}\n"));
        }
    }
    text
}

fn main() -> ExitCode {
    match handoff::hand_to_app(own_verbs_help) {
        Err(e) => return fail(&e),
        Ok(Some(code)) => return ExitCode::from(code),
        Ok(None) => {}
    }
    let mut cli = Cli::parse();
    // `remote run MACHINE VERB …` is `--server MACHINE VERB …`.
    if let Command::Remote {
        verb: RemoteVerb::Run { machine, verb },
    } = &cli.command
    {
        if cli.server.is_some() {
            return fail(&CliError::new(
                EXIT_ERROR,
                "name the machine in --server or in remote run, not both",
            ));
        }
        let argv = ["zetty-rs", "--server", machine.as_str()]
            .into_iter()
            .map(str::to_owned)
            .chain(verb.iter().cloned());
        cli = Cli::parse_from(argv);
        if let Command::Remote {
            verb: RemoteVerb::Run { .. },
        } = &cli.command
        {
            return fail(&CliError::new(
                EXIT_ERROR,
                "remote run names one machine; it cannot run remote run there",
            ));
        }
    }
    // `attach MACHINE:PANE` is `--server MACHINE attach PANE`.
    if let Command::Attach {
        target: Some(t), ..
    } = &cli.command
        && let Some((machine, _)) = t.rsplit_once(':')
    {
        if cli.server.is_some() {
            return fail(&CliError::new(
                EXIT_ERROR,
                "name the machine in --server or in attach, not both",
            ));
        }
        cli.server = Some(machine.to_owned());
    }
    let server = cli.server.or_else(|| std::env::var("ZETTY_SERVER").ok());
    match server.as_deref().map(client::Target::parse).transpose() {
        Ok(target) => client::set_target(target.unwrap_or(client::Target::Local)),
        Err(e) => {
            eprintln!("zetty-rs: {}", output::printable(&e.message));
            return ExitCode::from(e.code);
        }
    }
    match run(cli.command) {
        Ok(code) => ExitCode::from(code),
        Err(e) => fail(&e),
    }
}

/// A window verb: its help printed here when asked for anywhere before a
/// `--` (the app must never take a help request for the verb itself), else
/// sent to the app.
/// `scratch`: a throwaway terminal the server keeps; its short id.
fn scratch(focus: bool) -> Result<String, CliError> {
    let mut sup = client::supervisor()?;
    let pane = match request(&mut sup, Msg::Scratch { owner: None })? {
        Msg::ScratchMade { pane, .. } => pane,
        other => return Err(unexpected(&other)),
    };
    let short = pane.get(..8).unwrap_or(&pane).to_owned();
    if focus && handoff::app_attached(&mut sup) {
        layout::focus(&mut sup, &short);
    }
    Ok(short)
}

/// `config`: the app's while one is attached to the server, else the
/// config file edited here (and refused while the app runs unattached,
/// whose own `zetty config` would be overwritten by its next save).
/// Aimed at another machine it is always that machine's app's: this
/// machine's file is never the one meant.
fn config(args: &[String]) -> Result<(), CliError> {
    if asks_help("config", args) || !client::is_local() {
        return app_verb("config", args);
    }
    let view = handoff::local_view();
    if view.as_ref().is_some_and(|v| v.app) {
        return app_verb("config", args);
    }
    if handoff::app_answers() {
        return Err(CliError::new(
            client::EXIT_ERROR,
            "the Zetty app is running; its `zetty config` changes this",
        ));
    }
    out!(
        "{}",
        local_config::run(args, &zetty_config::files::Paths::current(), view.as_ref())?
    );
    Ok(())
}

fn app_verb(verb: &str, args: &[String]) -> Result<(), CliError> {
    if asks_help(verb, args) {
        let mut cli = <Cli as clap::CommandFactory>::command();
        // Built, so the verb's usage line names the binary as clap's own does.
        cli.build();
        if let Some(sub) = cli.find_subcommand_mut(verb) {
            let _ = sub.print_help();
            return Ok(());
        }
    }
    window::app(verb, args)
}

/// Whether `args` ask for the verb's help. `config` takes everything after
/// its key as the value, so only a flag before the key counts there (its
/// `--project` takes a value), as `zetty config` reads it.
fn asks_help(verb: &str, args: &[String]) -> bool {
    let is_help = |a: &String| a == "--help" || a == "-h";
    if verb != "config" {
        return args.iter().take_while(|a| *a != "--").any(is_help);
    }
    let mut rest = args.iter();
    if rest.next().is_some_and(is_help) {
        return true;
    }
    while let Some(arg) = rest.next() {
        if is_help(arg) {
            return true;
        }
        if !arg.starts_with('-') {
            return false;
        }
        if arg == "--project" {
            rest.next();
        }
    }
    false
}

fn fail(e: &CliError) -> ExitCode {
    eprintln!("zetty-rs: {}", output::printable(&e.message));
    ExitCode::from(e.code)
}
