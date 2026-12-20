//! zetty-holder: keeps one session's program, pty and screen, and serves them
//! on `<dir>/<name>.sock` until the program exits.
//!
//! zetty-holder --dir <holders dir> --name <name> --cwd <path> --cols <n>
//!              --rows <n> [--env K=V]... [--ready-fd <fd>] [--replay <file>]
//!              -- <command...>
//!
//! zettyd passes the session's own variables in `ZETTY_HOLDER_ENV`
//! (`zetty_proto::HOLDER_ENV`), not as `--env`, which stays for an older
//! zettyd: a command line is open to every user on the machine.

use std::fs::File;
use std::io::Write;
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::process::ExitCode;

use zetty_holder::server::{Config, Holder};

fn parse(mut args: impl Iterator<Item = String>) -> Result<Config, String> {
    let (mut dir, mut name, mut cwd, mut cols, mut rows) = (None, None, None, None, None);
    let mut env = Vec::new();
    let mut replay = None;
    let mut command = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| args.next().ok_or_else(|| format!("{flag} needs a value"));
        match arg.as_str() {
            "--dir" => dir = Some(PathBuf::from(value("--dir")?)),
            "--name" => name = Some(value("--name")?),
            "--cwd" => cwd = Some(PathBuf::from(value("--cwd")?)),
            "--cols" => {
                cols = Some(
                    value("--cols")?
                        .parse::<u16>()
                        .map_err(|e| format!("--cols: {e}"))?,
                )
            }
            "--rows" => {
                rows = Some(
                    value("--rows")?
                        .parse::<u16>()
                        .map_err(|e| format!("--rows: {e}"))?,
                )
            }
            "--env" => {
                let kv = value("--env")?;
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| format!("--env {kv:?} is not K=V"))?;
                env.push((k.to_owned(), v.to_owned()));
            }
            "--replay" => replay = Some(PathBuf::from(value("--replay")?)),
            // Taken before parsing, so even an argument error reaches it.
            "--ready-fd" => {
                value("--ready-fd")?;
            }
            "--" => {
                command.extend(args.by_ref());
                break;
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if command.is_empty() {
        return Err("no command after --".into());
    }
    Ok(Config {
        dir: dir.ok_or("--dir is required")?,
        name: name.ok_or("--name is required")?,
        cwd: cwd.ok_or("--cwd is required")?,
        cols: cols.ok_or("--cols is required")?,
        rows: rows.ok_or("--rows is required")?,
        env,
        command,
        replay,
    })
}

/// Takes the session's variables zettyd passed in `HOLDER_ENV` out of this
/// process's environment, so the session's program never sees the list
/// itself. Called first, before any other thread exists.
fn take_passed_env() -> Result<Vec<(String, String)>, String> {
    let name = zetty_proto::HOLDER_ENV;
    let Some(raw) = std::env::var_os(name) else {
        return Ok(Vec::new());
    };
    // SAFETY: main calls this before the holder starts any thread.
    unsafe { std::env::remove_var(name) };
    let pairs: Vec<(String, String)> = serde_json::from_str(&raw.to_string_lossy())
        .map_err(|e| format!("{name} is not a list of pairs: {e}"))?;
    if let Some((k, _)) = pairs
        .iter()
        .find(|(k, v)| k.is_empty() || k.contains(['=', '\0']) || v.contains('\0'))
    {
        return Err(format!("{name} names a variable it cannot set: {k:?}"));
    }
    Ok(pairs)
}

/// Takes the ready descriptor so the session's program never inherits it.
fn ready_file(fd: Option<i32>) -> Option<File> {
    let fd = fd?;
    // SAFETY: the descriptor was handed to us to own; F_SETFD on a bad one
    // just fails.
    unsafe {
        if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == -1 {
            return None;
        }
        Some(File::from_raw_fd(fd))
    }
}

/// Closes every descriptor above stderr except `keep`. macOS spawns holders
/// with POSIX_SPAWN_CLOEXEC_DEFAULT; Linux has no such flag, so a holder
/// drops what it inherited itself, before the session's program can inherit it.
#[cfg(target_os = "linux")]
fn close_inherited(keep: Option<i32>) {
    let fds: Vec<i32> = match std::fs::read_dir("/proc/self/fd") {
        Ok(dir) => dir
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect(),
        Err(_) => return,
    };
    for fd in fds.into_iter().filter(|&fd| fd > 2 && Some(fd) != keep) {
        // SAFETY: nothing in this process owns these yet; the read_dir handle
        // is already closed, and closing a stale number fails harmlessly.
        unsafe { libc::close(fd) };
    }
}

#[cfg(not(target_os = "linux"))]
fn close_inherited(_keep: Option<i32>) {}

fn report(ready: Option<File>, line: &str) {
    if let Some(mut f) = ready {
        let _ = writeln!(f, "{line}");
    }
}

/// The flags that take a value: their value is never read as a flag.
const VALUE_FLAGS: [&str; 8] = [
    "--dir",
    "--name",
    "--cwd",
    "--cols",
    "--rows",
    "--env",
    "--replay",
    "--ready-fd",
];

/// The holder's own arguments (before `--`) in flag position, each with the
/// argument after it: a flag's value (a session named `--permissions`) and
/// the session's command never pick a mode.
fn flags(raw: &[String]) -> Vec<(&str, Option<&str>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(arg) = raw.get(i) {
        if arg == "--" {
            break;
        }
        out.push((arg.as_str(), raw.get(i + 1).map(String::as_str)));
        i += if VALUE_FLAGS.contains(&arg.as_str()) || arg == "--request" {
            2
        } else {
            1
        };
    }
    out
}

/// `--permissions` / `--request KIND`: one report line (to the ready fd
/// when given, else stdout), then exit. None for a session's arguments.
fn grants_mode(raw: &[String], ready: Option<&File>) -> Option<ExitCode> {
    use zetty_holder::grants;
    let flags = flags(raw);
    let line = |value: serde_json::Value| {
        let text = value.to_string();
        match ready.and_then(|f| f.try_clone().ok()) {
            Some(f) => report(Some(f), &text),
            None => println!("{text}"),
        }
    };
    if flags.iter().any(|(f, _)| *f == "--permissions") {
        line(grants::report());
        return Some(ExitCode::SUCCESS);
    }
    let (_, kind) = flags.iter().find(|(f, _)| *f == "--request")?;
    let Some(grant) = kind.and_then(grants::Grant::parse) else {
        line(
            serde_json::json!({ "error": "--request needs full_disk, accessibility or screen_recording" }),
        );
        return Some(ExitCode::from(1));
    };
    grants::request(grant);
    line(grants::report());
    Some(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let passed = take_passed_env();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if flags(&raw).iter().any(|(f, _)| *f == "--version") {
        println!("zetty-holder {}", zetty_proto::VERSION);
        return ExitCode::SUCCESS;
    }
    let fd = flags(&raw)
        .into_iter()
        .find(|(f, _)| *f == "--ready-fd")
        .and_then(|(_, v)| v?.parse().ok());
    close_inherited(fd);
    let ready = ready_file(fd);
    let fail = |ready: Option<File>, msg: String| {
        eprintln!("zetty-holder: {msg}");
        report(ready, &serde_json::json!({ "error": msg }).to_string());
        ExitCode::from(1)
    };
    if let Some(code) = grants_mode(&raw, ready.as_ref()) {
        return code;
    }
    let config = match (parse(raw.into_iter()), passed) {
        (Ok(mut c), Ok(passed)) => {
            c.env.extend(passed);
            c
        }
        (Err(msg), _) | (_, Err(msg)) => return fail(ready, msg),
    };
    let holder = match Holder::start(config) {
        Ok(h) => h,
        Err(e) => return fail(ready, e.to_string()),
    };
    report(
        ready,
        &serde_json::to_string(holder.info()).unwrap_or_default(),
    );
    holder.run();
    ExitCode::SUCCESS
}
