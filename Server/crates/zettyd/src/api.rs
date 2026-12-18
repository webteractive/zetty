//! The supervisor's socket: list, create, resolve, and Info / Capture / Kill
//! passed on to a named session's holder.

use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use zetty_proto::local::socket_path;
use zetty_proto::{
    CreateSession, ErrorCode, Frame, MAX_FRAME, Msg, negotiate, read_frame, valid_name, write_frame,
};

use crate::registry::{Registry, holder_call};
use crate::spawn::spawn_holder;

/// A holder's Info or Capture reply deadline.
const HOLDER_TIMEOUT: Duration = Duration::from_secs(5);
/// Kill waits for the program to go: SIGHUP, then SIGKILL after 3 s.
const KILL_TIMEOUT: Duration = Duration::from_secs(8);
const DEFAULT_COLS: u16 = 80;
const DEFAULT_ROWS: u16 = 24;

pub struct State {
    pub registry: Registry,
    pub holder_exe: PathBuf,
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

pub async fn serve(listener: UnixListener, state: Arc<State>) {
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        // The directory is 0700 already; this is the second lock.
        if stream.peer_cred().map(|c| c.uid()).ok() != Some(uid) {
            continue;
        }
        tokio::spawn(connection(stream, state.clone()));
    }
}

async fn read_frame_async(s: &mut UnixStream) -> io::Result<Option<Frame>> {
    let mut len = [0u8; 4];
    match s.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_be_bytes(len) as usize;
    if n == 0 || n > MAX_FRAME {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("bad frame length {n}"),
        ));
    }
    let mut buf = vec![0u8; 4 + n];
    buf[..4].copy_from_slice(&len);
    s.read_exact(&mut buf[4..]).await?;
    read_frame(&mut &buf[..]).map_err(|e| io::Error::new(ErrorKind::InvalidData, e.to_string()))
}

async fn send(s: &mut UnixStream, m: Msg) -> io::Result<()> {
    let mut buf = Vec::new();
    write_frame(&mut buf, &Frame::Control(m))?;
    s.write_all(&buf).await
}

async fn connection(mut s: UnixStream, state: Arc<State>) {
    let _ = serve_connection(&mut s, &state).await;
}

async fn serve_connection(s: &mut UnixStream, state: &Arc<State>) -> io::Result<()> {
    match read_frame_async(s).await? {
        Some(Frame::Control(Msg::Hello { min, max, .. })) => match negotiate(min, max) {
            Ok(version) => {
                send(
                    s,
                    Msg::Welcome {
                        version,
                        server: format!("zettyd {}", env!("CARGO_PKG_VERSION")),
                    },
                )
                .await?
            }
            Err(refusal) => return send(s, refusal).await,
        },
        Some(_) => return send(s, error(ErrorCode::Unsupported, "say hello first")).await,
        None => return Ok(()),
    }
    while let Some(frame) = read_frame_async(s).await? {
        let reply = match frame {
            Frame::Control(m) => handle(m, state).await,
            _ => error(
                ErrorCode::Unsupported,
                "the supervisor takes no terminal bytes; attach to the session's holder",
            ),
        };
        send(s, reply).await?;
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, Msg> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| error(ErrorCode::Internal, e.to_string()))
}

async fn handle(m: Msg, state: &Arc<State>) -> Msg {
    match m {
        Msg::List => Msg::Sessions {
            sessions: state.registry.list(),
        },
        Msg::Create(c) => {
            let st = state.clone();
            blocking(move || create(&st, c)).await.unwrap_or_else(|e| e)
        }
        Msg::Resolve { name } => match state.registry.get(&name) {
            Some(_) => Msg::Resolved {
                socket: socket_path(state.registry.holders(), &name)
                    .display()
                    .to_string(),
            },
            None => error(ErrorCode::NotFound, format!("no session named {name}")),
        },
        Msg::To { name, msg } => {
            let timeout = match *msg {
                Msg::Info | Msg::Capture { .. } => HOLDER_TIMEOUT,
                Msg::Kill => KILL_TIMEOUT,
                ref other => {
                    return error(
                        ErrorCode::Unsupported,
                        format!("cannot pass {} to a session", kind(other)),
                    );
                }
            };
            if state.registry.get(&name).is_none() {
                return error(ErrorCode::NotFound, format!("no session named {name}"));
            }
            let st = state.clone();
            let n = name.clone();
            let result =
                blocking(move || holder_call(st.registry.holders(), &n, *msg, timeout)).await;
            match result {
                Ok(Ok(reply)) => {
                    if matches!(reply, Msg::Exited { .. }) {
                        state.registry.remove(&name);
                    }
                    reply
                }
                // A holder that did not answer may only be busy or stopped:
                // forget it only once it is really gone.
                Ok(Err(e)) if state.registry.get(&name).is_some() => error(
                    ErrorCode::Internal,
                    format!("session {name} did not answer ({e})"),
                ),
                Ok(Err(e)) => error(
                    ErrorCode::NotFound,
                    format!("session {name} has ended ({e})"),
                ),
                Err(e) => e,
            }
        }
        other => error(
            ErrorCode::Unsupported,
            format!("the supervisor does not take {}", kind(&other)),
        ),
    }
}

fn kind(m: &Msg) -> String {
    serde_json::to_value(m)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_owned))
        .unwrap_or_default()
}

fn random_name() -> String {
    let mut b = [0u8; 4];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = io::Read::read_exact(&mut f, &mut b);
    }
    format!("s-{:02x}{:02x}{:02x}{:02x}", b[0], b[1], b[2], b[3])
}

fn create(state: &State, c: CreateSession) -> Msg {
    let name = c.name.unwrap_or_else(random_name);
    if !valid_name(&name) {
        return error(
            ErrorCode::BadName,
            format!("bad session name {name:?}: use 1-64 of A-Z a-z 0-9 . _ -"),
        );
    }
    if state.registry.get(&name).is_some() {
        return error(
            ErrorCode::Exists,
            format!("a session named {name} already exists"),
        );
    }
    if let Some((k, _)) = c.env.iter().find(|(k, _)| k.is_empty() || k.contains('=')) {
        return error(
            ErrorCode::Unsupported,
            format!("bad environment variable name {k:?}"),
        );
    }
    let cwd = if c.cwd.is_empty() {
        std::env::var("HOME").unwrap_or_else(|_| "/".into())
    } else {
        c.cwd
    };
    let command = if c.command.is_empty() {
        vec![
            std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()),
            "-l".into(),
        ]
    } else {
        c.command
    };
    let cols = if c.cols == 0 { DEFAULT_COLS } else { c.cols };
    let rows = if c.rows == 0 { DEFAULT_ROWS } else { c.rows };

    let mut args: Vec<OsString> = vec![
        "--dir".into(),
        state.registry.holders().into(),
        "--name".into(),
        name.clone().into(),
    ];
    args.extend([
        "--cwd".into(),
        cwd.into(),
        "--cols".into(),
        cols.to_string().into(),
        "--rows".into(),
        rows.to_string().into(),
    ]);
    for (k, v) in &c.env {
        args.push("--env".into());
        args.push(format!("{k}={v}").into());
    }
    args.push("--".into());
    args.extend(command.into_iter().map(OsString::from));

    match spawn_holder(&state.holder_exe, &args) {
        Ok((_, info)) => {
            state.registry.insert(info.clone());
            Msg::Created(info)
        }
        // Two creates raced for the name; the holder's bind settled it.
        Err(e) if e.kind() == ErrorKind::Other && e.to_string().contains("is already running") => {
            error(
                ErrorCode::Exists,
                format!("a session named {name} already exists"),
            )
        }
        Err(e) => error(
            ErrorCode::Internal,
            format!("could not start the session: {e}"),
        ),
    }
}
