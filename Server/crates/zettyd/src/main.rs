//! zettyd serve [--holder <path>]: run the session supervisor.

use std::fs::OpenOptions;
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use zetty_proto::Msg;
use zettyd::accounts::AccountStore;
use zettyd::agents::{self, Agents};
use zettyd::api::{State, serve};
use zettyd::checkpoint;
use zettyd::client::Conn;
use zettyd::dirs::ServerDirs;
use zettyd::durable;
use zettyd::owners::{self, Owners};
use zettyd::recovery::{self, recover};
use zettyd::registry::Registry;
use zettyd::state::StateDirs;
use zettyd::workspace::Workspaces;

const USAGE: &str = "usage: zettyd serve [--holder <path>]\n       zettyd relay      (stdin/stdout to this machine's server, for ssh)\n       zettyd tailnet status | login | logout\n       zettyd serving --server on|off --app on|off   (what this machine serves its tailnet peers; kept for the next start)\n       zettyd setup [--off]   (agent hooks and the Claude Code mod for the server's panes)\n       zettyd update [--from <tarball>] [--check]   (Linux; the app updates it on macOS)\n       zettyd service install [--bin-dir <dir>] [--no-start] | uninstall | restart | status\n       zettyd --version | -V | version";

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("zettyd: {msg}");
    ExitCode::from(1)
}

fn main() -> ExitCode {
    #[cfg(feature = "tailnet")]
    zettyd::tailnet::prepare_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A help flag after any verb answers with the usage, rather than reaching
    // that verb's parser as an unknown argument. No verb takes a value that
    // starts with "-h".
    if args.first().is_some_and(|a| a == "help") || args.iter().any(|a| a == "--help" || a == "-h")
    {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let mut holder: Option<PathBuf> = None;
    match args.first().map(String::as_str) {
        Some("--version" | "-V" | "version") => {
            println!("zettyd {}", zetty_proto::VERSION);
            return ExitCode::SUCCESS;
        }
        Some("tailnet") => return tailnet_command(args.get(1).map(String::as_str)),
        Some("service") => return service_command(&args[1..]),
        Some("serving") => return serving_command(&args[1..]),
        Some("setup") => return setup_command(&args[1..]),
        Some("update") => return update_command(&args[1..]),
        Some("relay") => {
            return match zettyd::relay::run() {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("zettyd: {}", e.message);
                    ExitCode::from(e.code)
                }
            };
        }
        Some("serve") => {
            let mut rest = args[1..].iter();
            while let Some(a) = rest.next() {
                match a.as_str() {
                    "--holder" => match rest.next() {
                        Some(p) => holder = Some(PathBuf::from(p)),
                        None => return fail("--holder needs a path"),
                    },
                    other => return fail(format!("unknown argument {other:?}\n{USAGE}")),
                }
            }
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    match run(holder) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(e),
    }
}

/// `zettyd update [--from FILE] [--check]`.
fn update_command(args: &[String]) -> ExitCode {
    let mut from: Option<PathBuf> = None;
    let mut check = false;
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--from" => match rest.next() {
                Some(f) => from = Some(PathBuf::from(f)),
                None => return fail("--from needs a tarball"),
            },
            "--check" => check = true,
            other => return fail(format!("unknown argument {other:?}\n{USAGE}")),
        }
    }
    match zettyd::update::update(from.as_deref(), check) {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}

/// `zettyd setup [--off]`.
fn setup_command(args: &[String]) -> ExitCode {
    let off = match args {
        [] => false,
        [flag] if flag == "--off" => true,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let made = StateDirs::resolve().and_then(|dirs| {
        let accounts = AccountStore::load(dirs.accounts.clone())?;
        // Off undoes the home it was set up for.
        if off {
            zettyd::setup::Setup::as_marked(dirs.root, accounts.all())
        } else {
            zettyd::setup::Setup::new(dirs.root, accounts.all())
        }
    });
    let setup = match made {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    if !off && setup.mod_source.is_none() {
        eprintln!(
            "zettyd: no Claude Code mod beside this zettyd; set ZETTY_MOD_DIR to install one"
        );
    }
    let report = if off { setup.off() } else { setup.on() };
    if !off && let Some(w) = zettyd::claude_hooks::build_folder_warning(&setup.bin.join("zetty-rs"))
    {
        eprintln!("zettyd: {w}");
    }
    for line in &report.done {
        println!("{line}");
    }
    if report.done.is_empty() && report.failed.is_empty() {
        println!(
            "{}",
            if off {
                "setup is off"
            } else {
                "already set up"
            }
        );
    }
    for e in &report.failed {
        eprintln!("zettyd: {e}");
    }
    if report.failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// `zettyd service …`: the per-user LaunchAgent or systemd unit.
fn service_command(args: &[String]) -> ExitCode {
    use zettyd::service;
    let result = match args.first().map(String::as_str) {
        Some("install") => {
            let mut bin: Option<PathBuf> = None;
            let mut start = true;
            let mut rest = args[1..].iter();
            while let Some(a) = rest.next() {
                match a.as_str() {
                    "--bin-dir" => match rest.next() {
                        Some(d) => bin = Some(PathBuf::from(d)),
                        None => return fail("--bin-dir needs a folder"),
                    },
                    "--no-start" => start = false,
                    other => return fail(format!("unknown argument {other:?}\n{USAGE}")),
                }
            }
            let bin = match bin {
                Some(b) => b,
                None => match zettyd::setup::bin_dir() {
                    Ok(dir) => dir,
                    Err(e) => return fail(e),
                },
            };
            service::install(&bin, start)
        }
        Some("uninstall") if args.len() == 1 => service::uninstall(),
        Some("restart") if args.len() == 1 => service::restart(),
        Some("status") if args.len() == 1 => service::status(),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}

/// `serving --server on|off --app on|off`: writes the choice where zettyd
/// reads it at its start, and tells a zettyd running now (`SetServing`).
/// The app runs it before it installs, restarts or removes the service, so
/// zettyd never serves on a default nobody chose, nor goes on serving what
/// was turned off when its removal fails. No zettyd running is no error;
/// one that can't be told is.
fn serving_command(args: &[String]) -> ExitCode {
    let flag = |name: &str| -> Option<bool> {
        let at = args.iter().position(|a| a == name)?;
        match args.get(at + 1).map(String::as_str) {
            Some("on") => Some(true),
            Some("off") => Some(false),
            _ => None,
        }
    };
    let (Some(server), Some(app)) = (flag("--server"), flag("--app")) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if args.len() != 4 {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let dirs = match zettyd::state::StateDirs::resolve() {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    if let Err(e) = zettyd::serving::save(&dirs.root, zettyd::serving::Serving { server, app }) {
        return fail(e);
    }
    let Ok(server_dirs) = ServerDirs::locate() else {
        return ExitCode::SUCCESS;
    };
    let mut conn = match Conn::connect_within(&server_dirs.socket, "zettyd", Duration::from_secs(3))
    {
        Ok(c) => c,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return ExitCode::SUCCESS;
        }
        Err(e) => return fail(format!("the running zettyd was not told: {e}")),
    };
    match conn.request(Msg::SetServing { server, app }) {
        Ok(Msg::Serving { .. }) => ExitCode::SUCCESS,
        Ok(Msg::Error { message, .. }) => {
            fail(format!("the running zettyd was not told: {message}"))
        }
        Ok(other) => fail(format!("unexpected answer {other:?}")),
        Err(e) => fail(format!("the running zettyd was not told: {e}")),
    }
}

/// `zettyd tailnet status|login|logout`: asks the running server.
fn tailnet_command(verb: Option<&str>) -> ExitCode {
    let request = match verb {
        Some("status") => Msg::GetTailnet,
        Some("login") => Msg::TailnetLogin,
        Some("logout") => Msg::TailnetLogout,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let dirs = match ServerDirs::locate() {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    // Signing in may wait on Tailscale for its page.
    let mut conn = match Conn::connect_within(&dirs.socket, "zettyd", Duration::from_secs(30)) {
        Ok(c) => c,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            eprintln!("zettyd: zettyd is not running");
            return ExitCode::from(3);
        }
        Err(e) => return fail(e),
    };
    match conn.request(request) {
        Ok(Msg::Tailnet { tailnet }) => {
            println!("{}", tailnet.describe());
            ExitCode::SUCCESS
        }
        Ok(Msg::Error { message, .. }) => fail(message),
        Ok(other) => fail(format!("unexpected answer {other:?}")),
        Err(e) => fail(e),
    }
}

fn run(holder: Option<PathBuf>) -> io::Result<()> {
    let dirs = ServerDirs::resolve()?;
    let holder_exe = match holder {
        Some(p) => p,
        None => std::env::current_exe()?.with_file_name("zetty-holder"),
    };
    if !holder_exe.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no holder at {}", holder_exe.display()),
        ));
    }

    // One supervisor per directory. The lock dies with the process, so a
    // crashed supervisor never blocks the next one.
    let mut lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&dirs.lock)?;
    // SAFETY: flock on an open descriptor.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == -1 {
        let mut pid = String::new();
        let _ = lock.read_to_string(&mut pid);
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "zettyd is already running (pid {}) for {}",
                pid.trim(),
                dirs.root.display()
            ),
        ));
    }
    lock.set_len(0)?;
    lock.rewind()?;
    write!(lock, "{}", std::process::id())?;

    zettyd::reap::start();
    let registry = Registry::new(dirs.holders.clone());
    registry.scan()?;

    // Holding the lock, any socket file here is a dead supervisor's.
    let _ = std::fs::remove_file(&dirs.socket);
    let listener = std::os::unix::net::UnixListener::bind(&dirs.socket)?;
    std::fs::set_permissions(&dirs.socket, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;

    let state_dirs = StateDirs::resolve()?;
    let _ = durable::sweep_temps(&state_dirs.root, Duration::from_secs(60));
    let accounts = Arc::new(AccountStore::load(state_dirs.accounts.clone())?);
    // Before any pane starts, recovered ones included.
    let setup_on = zettyd::setup::marker(&state_dirs.root).exists();
    match zettyd::setup::bin_dir().and_then(|bin| {
        let setup = zettyd::setup::Setup::as_marked(state_dirs.root.clone(), accounts.all())?;
        Ok((bin, setup))
    }) {
        Ok((bin, setup)) => {
            zettyd::setup::init_panes(state_dirs.root.clone(), bin, setup.home.clone());
            // Once set up, kept set up: a new account's folder, a harness
            // installed since, a newer mod.
            if setup_on {
                std::thread::spawn(move || {
                    for e in setup.on().failed {
                        eprintln!("zettyd: setup: {e}");
                    }
                });
            }
        }
        // Off, nothing is lost; on, panes would quietly go without it.
        Err(e) if setup_on => eprintln!(
            "zettyd: setup is on, but this server cannot apply it (panes get no ZETTY_BIN or mod): {e}"
        ),
        Err(_) => {}
    }
    let mut workspace = Workspaces::load(&state_dirs, accounts.clone())?;
    let paths = zetty_config::files::Paths::current();
    let project_settings = zettyd::project_settings::ProjectSettingsView::open(&paths);
    workspace.use_project_settings(project_settings.clone());
    let recovered = recover(
        &registry,
        &holder_exe,
        &workspace.workspace(),
        &accounts.all(),
        &state_dirs,
        &project_settings,
    );
    // Scratch projects whose sessions are all gone (a reboot, or ended
    // while zettyd was off) go: they are never rebuilt.
    if let Err(e) = workspace.drop_dead_scratch(&registry) {
        eprintln!("zettyd: could not drop the ended scratch projects: {e}");
    }
    if recovered.rebooted
        && let Err(e) = workspace.bring_home()
    {
        eprintln!("zettyd: could not save the panes brought back from zmx and the app: {e}");
    }
    if recovered.rebooted {
        eprintln!(
            "zettyd: after a reboot, rebuilt {} pane(s){}",
            recovered.started,
            if recovered.failed > 0 {
                format!(", {} failed", recovered.failed)
            } else {
                String::new()
            }
        );
    }
    let resumes = recovered.resumes;
    let snapshots = state_dirs.snapshots.clone();
    let registry = Arc::new(registry);
    // Sessions a stopped server left half ended: in the background, as
    // each may take its program's kill grace.
    std::thread::spawn({
        let registry = registry.clone();
        move || zettyd::sessions::end_left_over(&registry)
    });
    // Handoff briefs no job of this run waits on, past their day.
    std::thread::spawn(zettyd::pane_handoff::sweep_at_start);
    let agents = {
        let ws = workspace.workspace();
        Agents::kept_in(
            state_dirs.root.join(zettyd::agents::KEPT),
            !recovered.rebooted,
            |pane| {
                ws.find_pane(pane)
                    .is_some_and(|(project, _, _)| !project.hibernated)
            },
        )
    };
    let state = Arc::new(State {
        registry,
        holder_exe: Arc::new(holder_exe),
        workspace,
        owners: Owners::new(owners::grace()),
        agents,
        hibernations: Default::default(),
        wakes: Default::default(),
        settings: zettyd::settings::Settings::open(&paths),
        project_settings,
        auto: Default::default(),
        start_locked: Default::default(),
        owns_hibernation: zettyd::api::handed_over(&state_dirs.root).into(),
        app: Default::default(),
        transport: OnceLock::new(),
        node_start: Default::default(),
        state_root: state_dirs.root.clone(),
        callers: Default::default(),
        serving: tokio::sync::watch::Sender::new(zettyd::serving::load(&state_dirs.root)),
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let listener = tokio::net::UnixListener::from_std(listener)?;
        tokio::spawn(checkpoint::run(state.clone(), snapshots));
        tokio::spawn(agents::run_probes(state.clone()));
        tokio::spawn(zettyd::auto_hibernate::run(state.clone()));
        tokio::spawn(zettyd::scratch::run(state.clone()));
        zettyd::wake::retype_at_start(&state);
        for resume in resumes {
            let holders = state.registry.holders().to_path_buf();
            tokio::task::spawn_blocking(move || {
                if let Err(why) = recovery::type_resume(&holders, &resume) {
                    eprintln!(
                        "zettyd: left {} as a plain shell, its agent not resumed: {why}",
                        resume.session
                    );
                }
            });
        }
        // Started once serving: reading the saved sign-in can wait on a
        // Keychain prompt (an ad-hoc rebuild), which must not hold up this
        // machine's own clients.
        let starting = state.clone();
        tokio::spawn(async move {
            if let Err(Msg::Error { message, .. }) = zettyd::api::start_node(&starting, false).await
            {
                eprintln!("zettyd: Tailscale not started: {message}");
            }
        });
        let unclaimed = owners::owning_tokens(&state.workspace.workspace());
        state.owners.expire_unclaimed(&state, unclaimed);
        tokio::spawn(owners::watch(state.clone()));
        serve(listener, state).await;
        Ok::<(), io::Error>(())
    })?;
    drop(lock);
    Ok(())
}
