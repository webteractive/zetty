//! The workspace the server owns: edits come in one at a time, start and end
//! the sessions they create and remove, are saved before they count, and
//! go out to every subscriber in order.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::{Mutex, broadcast};
use zetty_model::{Applied, Edit, EditError, Pane, Workspace};
use zetty_proto::{ErrorCode, Msg};

use crate::durable::{self, Source};
use crate::registry::Registry;
use crate::sessions::{self, SessionSpec};
use crate::state::StateDirs;

/// The workspace file format this server reads and writes.
pub const VERSION: u32 = 1;

/// One state of the workspace, as sent to subscribers.
#[derive(Clone)]
pub struct Change {
    pub seq: u64,
    pub workspace: Arc<serde_json::Value>,
}

impl Change {
    pub fn msg(&self) -> Msg {
        Msg::WorkspaceChanged {
            seq: self.seq,
            workspace: (*self.workspace).clone(),
        }
    }
}

pub struct Workspaces {
    current: Mutex<Workspace>,
    changes: broadcast::Sender<Change>,
    file: PathBuf,
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

fn change(ws: &Workspace) -> Change {
    Change {
        seq: ws.seq,
        workspace: Arc::new(serde_json::to_value(ws).unwrap_or_default()),
    }
}

impl Workspaces {
    /// Reads the saved workspace, falling back to the previous generation if
    /// the newest is unreadable. Two unreadable files are moved aside and the
    /// server starts empty: an empty workspace ends no session, it only stops
    /// listing them. A file from a newer server is refused.
    pub fn load(dirs: &StateDirs) -> io::Result<Workspaces> {
        let file = dirs.workspace.clone();
        let parse = |b: &[u8]| serde_json::from_slice::<Workspace>(b).ok();
        let ws = match durable::read_with_fallback(&file, parse) {
            Ok(Some((ws, source))) => {
                if source == Source::Backup {
                    eprintln!(
                        "zettyd: {} was unreadable; using its backup",
                        file.display()
                    );
                }
                ws
            }
            Ok(None) => Workspace::default(),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let stamp = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                for p in [file.clone(), durable::backup_path(&file)?] {
                    let mut aside = p.clone().into_os_string();
                    aside.push(format!(".corrupt-{stamp}"));
                    let _ = std::fs::rename(&p, aside);
                }
                eprintln!(
                    "zettyd: {} and its backup were unreadable; moved aside, starting empty",
                    file.display()
                );
                Workspace::default()
            }
            Err(e) => return Err(e),
        };
        if ws.version > VERSION {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "{} is from a newer zettyd (format {})",
                    file.display(),
                    ws.version
                ),
            ));
        }
        let (changes, _) = broadcast::channel(64);
        Ok(Workspaces {
            current: Mutex::new(ws),
            changes,
            file,
        })
    }

    /// The workspace, outside any runtime (start-up, before serving).
    pub fn blocking_snapshot(&self) -> Workspace {
        self.current.blocking_lock().clone()
    }

    pub async fn current(&self) -> Change {
        change(&*self.current.lock().await)
    }

    pub async fn workspace(&self) -> Workspace {
        self.current.lock().await.clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.changes.subscribe()
    }

    /// Applies one edit: starts the sessions it creates and saves the result
    /// before it becomes current, so a failure leaves nothing changed. The
    /// sessions it removes end afterwards, in the background.
    pub async fn edit(
        &self,
        registry: &Arc<Registry>,
        holder_exe: &Arc<PathBuf>,
        edit: Edit,
    ) -> Result<(u64, Applied), Msg> {
        let mut current = self.current.lock().await;
        let mut next = current.clone();
        let applied = next.apply(edit).map_err(|e| match e {
            EditError::NotFound(_) => error(ErrorCode::NotFound, e.to_string()),
            _ => error(ErrorCode::Unsupported, e.to_string()),
        })?;

        let (reg, exe, created) = (
            registry.clone(),
            holder_exe.clone(),
            applied.created.clone(),
        );
        let started = tokio::task::spawn_blocking(move || start_all(&reg, &exe, &created))
            .await
            .map_err(|e| error(ErrorCode::Internal, e.to_string()))?;
        let started = match started {
            Ok(names) => names,
            Err((names, e)) => {
                end_in_background(registry, names);
                return Err(error(
                    ErrorCode::Internal,
                    format!("could not start a session: {e}"),
                ));
            }
        };

        let bytes = serde_json::to_vec_pretty(&next)
            .map_err(|e| error(ErrorCode::Internal, e.to_string()))?;
        let file = self.file.clone();
        let saved = tokio::task::spawn_blocking(move || durable::write(&file, &bytes))
            .await
            .map_err(|e| error(ErrorCode::Internal, e.to_string()))?;
        if let Err(e) = saved {
            end_in_background(registry, started);
            return Err(error(
                ErrorCode::Internal,
                format!("could not save the workspace: {e}"),
            ));
        }

        *current = next;
        let seq = current.seq;
        let _ = self.changes.send(change(&current));
        drop(current);
        end_in_background(
            registry,
            applied.removed.iter().map(|p| p.session.clone()).collect(),
        );
        Ok((seq, applied))
    }
}

/// The session a pane runs: the server's login shell in the pane's folder.
pub fn pane_spec(pane: &Pane, replay: Option<PathBuf>) -> SessionSpec {
    let cwd = if std::path::Path::new(&pane.cwd).is_dir() {
        pane.cwd.clone()
    } else {
        sessions::home()
    };
    SessionSpec {
        name: pane.session.clone(),
        cwd,
        command: Vec::new(),
        env: vec![("ZETTY_PANE".into(), pane.id.to_string())],
        cols: 0,
        rows: 0,
        replay,
    }
}

/// Starts a session per pane. On failure, returns the names already started
/// (for the caller to end) and the error.
fn start_all(
    registry: &Registry,
    exe: &std::path::Path,
    panes: &[Pane],
) -> Result<Vec<String>, (Vec<String>, io::Error)> {
    let mut started = Vec::new();
    for pane in panes {
        // A session left over under this pane's name (a wake right after a
        // hibernate, before the old one finished ending) goes first.
        if registry.get(&pane.session).is_some() {
            sessions::end(registry, &pane.session);
        }
        match sessions::start(registry, exe, pane_spec(pane, None)) {
            Ok(_) => started.push(pane.session.clone()),
            Err(e) => return Err((started, e)),
        }
    }
    Ok(started)
}

fn end_in_background(registry: &Arc<Registry>, names: Vec<String>) {
    if names.is_empty() {
        return;
    }
    let reg = registry.clone();
    tokio::task::spawn_blocking(move || {
        for name in names {
            sessions::end(&reg, &name);
        }
    });
}
