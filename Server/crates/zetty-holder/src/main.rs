//! zetty-holder: keeps one session's program, pty and screen, and serves them
//! on `<dir>/<name>.sock` until the program exits.
//!
//! zetty-holder --dir <holders dir> --name <name> --cwd <path> --cols <n>
//!              --rows <n> [--env K=V]... [--ready-fd <fd>] -- <command...>

use std::fs::File;
use std::io::Write;
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::process::ExitCode;

use zetty_holder::server::{Config, Holder};

fn parse(mut args: impl Iterator<Item = String>) -> Result<Config, String> {
    let (mut dir, mut name, mut cwd, mut cols, mut rows) = (None, None, None, None, None);
    let mut env = Vec::new();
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
    })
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

fn report(ready: Option<File>, line: &str) {
    if let Some(mut f) = ready {
        let _ = writeln!(f, "{line}");
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.iter().any(|a| a == "--version") && !raw.iter().any(|a| a == "--") {
        println!("zetty-holder {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let fd = raw
        .windows(2)
        .find(|w| w[0] == "--ready-fd")
        .and_then(|w| w[1].parse().ok());
    let ready = ready_file(fd);
    let fail = |ready: Option<File>, msg: String| {
        eprintln!("zetty-holder: {msg}");
        report(ready, &serde_json::json!({ "error": msg }).to_string());
        ExitCode::from(1)
    };
    let config = match parse(raw.into_iter()) {
        Ok(c) => c,
        Err(msg) => return fail(ready, msg),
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
