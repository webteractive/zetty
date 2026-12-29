//! The workspace the server owns: edits come in one at a time, start and end
//! the sessions they create and remove, are saved before they count, and
//! go out to every subscriber in order.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use tokio::sync::{Mutex, broadcast};
use zetty_model::accounts::Account;
use zetty_model::{Applied, Edit, EditError, Pane, Workspace};
use zetty_proto::{ErrorCode, Msg, SessionInfo};

use crate::accounts::AccountStore;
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
    /// Held by an edit from start to finish; edits go one at a time.
    current: Mutex<Workspace>,
    /// What readers see: the last state an edit committed. Never held across
    /// an await, so reading never waits for an edit starting sessions.
    latest: RwLock<(Change, Arc<Workspace>)>,
    changes: broadcast::Sender<Change>,
    file: PathBuf,
    set_aside: bool,
    accounts: Arc<AccountStore>,
    /// The app's settings per project: a pane's environment comes from it
    /// where it has an entry.
    project_settings: Option<Arc<crate::project_settings::ProjectSettingsView>>,
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

/// An edit's reply as clients get it: a project it took out (`released`)
/// comes without its environment, as `change` and `export` send none.
pub fn applied_for_clients(mut applied: Applied) -> serde_json::Value {
    if let Some(p) = applied.released.as_mut() {
        p.env.clear();
    }
    serde_json::to_value(applied).unwrap_or_default()
}

/// What clients see (`GetWorkspace`, `WorkspaceChanged`), a tailnet peer
/// included: the workspace without each project's environment, whose
/// values (often keys) stay in the server, which gives them to its panes.
fn change(ws: &Workspace) -> Change {
    let mut value = serde_json::to_value(ws).unwrap_or_default();
    if let Some(projects) = value.get_mut("projects").and_then(|p| p.as_array_mut()) {
        for p in projects.iter_mut().filter_map(|p| p.as_object_mut()) {
            p.remove("env");
        }
    }
    Change {
        seq: ws.seq,
        workspace: Arc::new(value),
    }
}

impl Workspaces {
    /// Reads the saved workspace, falling back to the previous generation if
    /// the newest does not parse or fails `Workspace::validate`. Two files that do not parse are moved aside
    /// and the server starts empty: an empty workspace ends no session, it
    /// only stops listing them. A file that cannot be read (permissions, a
    /// disk error) or comes from a newer server is refused, never replaced.
    pub fn load(dirs: &StateDirs, accounts: Arc<AccountStore>) -> io::Result<Workspaces> {
        let file = dirs.workspace.clone();
        let newer = Cell::new(None);
        let parse = |b: &[u8]| {
            let version = serde_json::from_slice::<serde_json::Value>(b)
                .ok()
                .and_then(|v| v.get("version")?.as_u64());
            if let Some(v) = version
                && v > u64::from(VERSION)
            {
                newer.set(Some(v));
                return None;
            }
            // One that parses but does not hold together counts as
            // unreadable: its sessions are what this server starts and ends.
            let mut ws = serde_json::from_slice::<Workspace>(b).ok()?;
            match ws.validate() {
                Ok(()) => Some(ws),
                Err(why) => {
                    eprintln!("zettyd: a saved workspace does not hold together: {why}");
                    None
                }
            }
        };
        let loaded = durable::read_with_fallback(&file, parse);
        // Checked first: a newer file must not lose to an older backup,
        // nor be moved aside as unreadable.
        if let Some(version) = newer.get() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "{} is from a newer zettyd (format {version})",
                    file.display()
                ),
            ));
        }
        let mut set_aside = false;
        let ws = match loaded {
            Ok(Some((ws, source))) => {
                if source == Source::Backup {
                    // Aside before the next save, which would otherwise
                    // make the unreadable file the backup.
                    let moved = durable::set_aside(&file);
                    eprintln!(
                        "zettyd: {} was unreadable; using its backup{}",
                        file.display(),
                        if moved.is_ok() { " (moved aside)" } else { "" }
                    );
                }
                ws
            }
            Ok(None) => Workspace::default(),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                for p in [file.clone(), durable::backup_path(&file)?] {
                    let _ = durable::set_aside(&p);
                }
                eprintln!(
                    "zettyd: {} and its backup were unreadable; moved aside, starting empty",
                    file.display()
                );
                set_aside = true;
                Workspace::default()
            }
            Err(e) => return Err(e),
        };
        let (changes, _) = broadcast::channel(64);
        Ok(Workspaces {
            latest: RwLock::new((change(&ws), Arc::new(ws.clone()))),
            current: Mutex::new(ws),
            changes,
            file,
            set_aside,
            accounts,
            project_settings: None,
        })
    }

    /// Takes each new pane's environment from the app's project settings
    /// where they have an entry for its project.
    pub fn use_project_settings(
        &mut self,
        view: Arc<crate::project_settings::ProjectSettingsView>,
    ) {
        self.project_settings = Some(view);
    }

    /// After a reboot, before the server serves: every pane of an awake
    /// project that lived in zmx or the app is the server's (recovery has
    /// started it). Saved at once. Readers see the marks cleared either
    /// way, as the panes run here; on a save error only the file keeps
    /// them, until the next edit saves them cleared.
    pub fn bring_home(&mut self) -> io::Result<usize> {
        let ws = self.current.get_mut();
        let moved = ws.bring_home();
        if moved.is_empty() {
            return Ok(0);
        }
        *self.latest.get_mut().unwrap_or_else(|e| e.into_inner()) =
            (change(ws), Arc::new(ws.clone()));
        let bytes = serde_json::to_vec_pretty(&*ws).map_err(io::Error::other)?;
        durable::write(&self.file, &bytes)?;
        Ok(moved.len())
    }

    /// Removes every scratch project none of whose sessions runs any more,
    /// and saves; the number removed.
    pub fn drop_dead_scratch(&mut self, registry: &Registry) -> io::Result<usize> {
        let ws = self.current.get_mut();
        let before = ws.projects.len();
        ws.projects.retain(|p| {
            !p.scratch
                || p.tabs
                    .iter()
                    .flat_map(|t| t.root.panes())
                    .any(|q| registry.get(&q.session).is_some())
        });
        let dropped = before - ws.projects.len();
        if dropped == 0 {
            return Ok(0);
        }
        *self.latest.get_mut().unwrap_or_else(|e| e.into_inner()) =
            (change(ws), Arc::new(ws.clone()));
        let bytes = serde_json::to_vec_pretty(&*ws).map_err(io::Error::other)?;
        durable::write(&self.file, &bytes)?;
        Ok(dropped)
    }

    pub fn accounts(&self) -> &Arc<AccountStore> {
        &self.accounts
    }

    /// Whether the saved workspace could not be read and was set aside: its
    /// panes' screens are then kept, for whoever restores it by hand.
    pub fn was_set_aside(&self) -> bool {
        self.set_aside
    }

    fn latest(&self) -> std::sync::RwLockReadGuard<'_, (Change, Arc<Workspace>)> {
        self.latest.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn current(&self) -> Change {
        self.latest().0.clone()
    }

    pub fn workspace(&self) -> Arc<Workspace> {
        self.latest().1.clone()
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
        // A project switched back to the app and then over again: its
        // panes that stayed on the server are adopted, not restarted.
        let adopt = matches!(edit, Edit::ImportProject { .. });
        let replace = matches!(edit, Edit::ReplaceProject { .. });
        let applied = next.apply(edit).map_err(|e| match e {
            EditError::NotFound(_) => error(ErrorCode::NotFound, e.to_string()),
            EditError::Exists(_) => error(ErrorCode::Exists, e.to_string()),
            _ => error(ErrorCode::Unsupported, e.to_string()),
        })?;
        // The app sends a switched project after every save that changed
        // it, also when only what the server drops changed: one that leaves
        // the copy as it was costs no write and no broadcast.
        if replace && next.projects == current.projects {
            return Ok((current.seq, applied));
        }

        // The holders an edit removes, as they are now: ending them later
        // must not reach a newer holder that takes the same name. A pane in
        // zmx or the app has none here, whatever runs under its name.
        let removed: Vec<SessionInfo> = applied
            .removed
            .iter()
            .filter(|p| p.elsewhere.is_none())
            .filter_map(|p| registry.get(&p.session))
            .collect();
        let created: Vec<(Pane, BTreeMap<String, String>)> = applied
            .created
            .iter()
            .filter(|p| !(adopt && registry.get(&p.session).is_some()))
            .map(|p| {
                let env = next
                    .panes()
                    .find(|(_, _, q)| q.id == p.id)
                    .map(|(project, _, _)| match &self.project_settings {
                        Some(view) => view.env(project),
                        None => project.env.clone(),
                    })
                    .unwrap_or_default();
                (p.clone(), env)
            })
            .collect();
        let (reg, exe, accounts) = (registry.clone(), holder_exe.clone(), self.accounts.all());
        let started =
            tokio::task::spawn_blocking(move || start_all(&reg, &exe, &created, &accounts))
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

        let seq = next.seq;
        let committed = change(&next);
        *self.latest.write().unwrap_or_else(|e| e.into_inner()) =
            (committed.clone(), Arc::new(next.clone()));
        *current = next;
        let _ = self.changes.send(committed);
        drop(current);
        end_in_background(registry, removed);
        Ok((seq, applied))
    }
}

/// The session a pane runs: the server's login shell in the pane's folder,
/// with its project's environment, under the pane's account if it has one
/// (the account wins a clash, as in the app).
pub fn pane_spec(
    pane: &Pane,
    project_env: &BTreeMap<String, String>,
    replay: Option<PathBuf>,
    accounts: &[Account],
) -> SessionSpec {
    let cwd = if std::path::Path::new(&pane.cwd).is_dir() {
        pane.cwd.clone()
    } else {
        sessions::home()
    };
    SessionSpec {
        name: pane.session.clone(),
        cwd,
        command: Vec::new(),
        env: std::iter::once(("ZETTY_PANE".to_owned(), pane.id.to_string()))
            .chain(project_env.iter().map(|(k, v)| (k.clone(), v.clone())))
            .chain(
                pane.account
                    .as_ref()
                    .and_then(|id| accounts.iter().find(|a| &a.id == id))
                    .and_then(Account::env),
            )
            .chain(crate::setup::pane_env(
                project_env
                    .get(zetty_model::setup::PLUGIN_DIRS_VAR)
                    .map(String::as_str),
            ))
            .collect(),
        cols: 0,
        rows: 0,
        replay,
    }
}

/// Starts a session per pane. On failure, returns the sessions already
/// started (for the caller to end) and the error.
fn start_all(
    registry: &Registry,
    exe: &std::path::Path,
    panes: &[(Pane, BTreeMap<String, String>)],
    accounts: &[Account],
) -> Result<Vec<SessionInfo>, (Vec<SessionInfo>, io::Error)> {
    let mut started = Vec::new();
    for (pane, env) in panes {
        // A session left over under this pane's name (a wake right after a
        // hibernate, before the old one finished ending) goes first.
        match sessions::replace(registry, exe, pane_spec(pane, env, None, accounts)) {
            Ok(info) => started.push(info),
            Err(e) => return Err((started, e)),
        }
    }
    Ok(started)
}

fn end_in_background(registry: &Arc<Registry>, sessions: Vec<SessionInfo>) {
    if sessions.is_empty() {
        return;
    }
    let reg = registry.clone();
    tokio::task::spawn_blocking(move || sessions::end_many(&reg, &sessions));
}

#[cfg(test)]
mod tests {
    use super::*;
    use zetty_model::Owner;
    use zetty_model::agents::Harness;

    /// The holder sets a spec's variables in order, so the last of a name
    /// is the one the pane gets.
    fn last<'a>(spec: &'a SessionSpec, name: &str) -> Option<&'a str> {
        spec.env
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn the_panes_account_wins_over_its_projects_environment() {
        let account = Account::new(Harness::Claude, "work", "/Users/me/.claude-work").unwrap();
        let mut pane = Pane::new("/tmp".into(), Owner::Server);
        pane.account = Some(account.id.clone());
        let env = BTreeMap::from([
            (
                "CLAUDE_CONFIG_DIR".to_owned(),
                "/Users/me/.claude-stale".to_owned(),
            ),
            ("API_BASE".to_owned(), "http://localhost:8000".to_owned()),
        ]);
        let spec = pane_spec(&pane, &env, None, &[account]);
        assert_eq!(
            last(&spec, "CLAUDE_CONFIG_DIR"),
            Some("/Users/me/.claude-work")
        );
        assert_eq!(last(&spec, "API_BASE"), Some("http://localhost:8000"));
        assert_eq!(
            last(&spec, "ZETTY_PANE"),
            Some(pane.id.to_string().as_str())
        );
    }
}
