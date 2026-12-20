//! The sessions the supervisor knows: found by scanning the holders directory
//! at start, added as it creates them, dropped once their holder is gone.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zetty_proto::local::{meta_path, socket_path};
use zetty_proto::{Msg, SessionInfo, valid_name};

use crate::client::Conn;

/// How long a holder has to answer during the start-up scan.
pub const SCAN_TIMEOUT: Duration = Duration::from_secs(1);

pub struct Registry {
    holders: PathBuf,
    sessions: Mutex<BTreeMap<String, SessionInfo>>,
    /// One lock per session name, held while a holder of that name is being
    /// ended or started, so the two never interleave.
    names: Mutex<BTreeMap<String, Arc<Mutex<()>>>>,
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks the process exists.
    pid > 0 && unsafe { libc::kill(pid, 0) } == 0
}

/// One request to a holder, with a reply deadline.
pub fn holder_call(holders: &Path, name: &str, msg: Msg, timeout: Duration) -> io::Result<Msg> {
    let mut conn = Conn::to_holder(&socket_path(holders, name), "zettyd", timeout)?;
    conn.request(msg)
}

fn read_meta(holders: &Path, name: &str) -> Option<SessionInfo> {
    let info: SessionInfo =
        serde_json::from_slice(&std::fs::read(meta_path(holders, name)).ok()?).ok()?;
    (info.name == name).then_some(info)
}

/// Proof the holder of `name` is gone, from the error a call to it met: its
/// socket is missing, or refuses connections while its lock is not held,
/// whatever process now has its pid. A full queue refuses too (a holder
/// stopped or not accepting, its callers' connections piled up): its lock
/// tells it apart.
pub fn nobody_listening(holders: &Path, name: &str, e: &io::Error) -> bool {
    match e.kind() {
        io::ErrorKind::NotFound => true,
        io::ErrorKind::ConnectionRefused => !zetty_proto::local::holder_running(holders, name),
        _ => false,
    }
}

fn remove_files(holders: &Path, name: &str) {
    let _ = std::fs::remove_file(socket_path(holders, name));
    let _ = std::fs::remove_file(meta_path(holders, name));
    let _ = std::fs::remove_file(zetty_proto::local::lock_path(holders, name));
}

impl Registry {
    pub fn new(holders: PathBuf) -> Registry {
        Registry {
            holders,
            sessions: Mutex::new(BTreeMap::new()),
            names: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn holders(&self) -> &Path {
        &self.holders
    }

    /// Registers every holder still running; removes the files of those that
    /// are gone (killed, or with a reboot).
    pub fn scan(&self) -> io::Result<()> {
        let mut names = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(&self.holders)? {
            let path = entry?.path();
            let (Some(stem), Some(ext)) =
                (path.file_stem().and_then(|s| s.to_str()), path.extension())
            else {
                continue;
            };
            if (ext == "json" || ext == "sock" || ext == "lock") && valid_name(stem) {
                names.insert(stem.to_owned());
            }
        }
        for name in names {
            let answer = holder_call(&self.holders, &name, Msg::Info, SCAN_TIMEOUT);
            if let Ok(Msg::InfoReply(info)) = &answer
                && info.name == name
            {
                self.insert((**info).clone());
                continue;
            }
            // Nobody listening is proof the holder is gone, even when its pid
            // now belongs to another process. Any other failure (stopped,
            // busy, a newer protocol) is not: then only a dead pid is.
            if answer
                .as_ref()
                .is_err_and(|e| nobody_listening(&self.holders, &name, e))
            {
                remove_files(&self.holders, &name);
                continue;
            }
            match read_meta(&self.holders, &name) {
                Some(info) if alive(info.holder_pid) => self.insert(info),
                Some(_) => remove_files(&self.holders, &name),
                None => {}
            }
        }
        Ok(())
    }

    pub fn insert(&self, info: SessionInfo) {
        self.lock().insert(info.name.clone(), info);
    }

    pub fn remove(&self, name: &str) {
        self.lock().remove(name);
    }

    /// Forgets the session only if it is still the holder with this pid.
    pub fn remove_if(&self, name: &str, holder_pid: i32) {
        let mut sessions = self.lock();
        if sessions
            .get(name)
            .is_some_and(|s| s.holder_pid == holder_pid)
        {
            sessions.remove(name);
        }
    }

    /// The lock that orders ending and starting holders named `name`.
    pub fn name_lock(&self, name: &str) -> Arc<Mutex<()>> {
        let mut names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        names.retain(|_, l| Arc::strong_count(l) > 1);
        names.entry(name.to_owned()).or_default().clone()
    }

    /// The session, if its holder is still there.
    pub fn get(&self, name: &str) -> Option<SessionInfo> {
        self.prune();
        self.lock().get(name).cloned()
    }

    /// Every live session, sorted by name.
    /// Every live session, at its size now: a resize goes straight to the
    /// holder, which writes it to its meta file, so that is read here.
    pub fn list(&self) -> Vec<SessionInfo> {
        self.prune();
        let mut sessions: Vec<SessionInfo> = self.lock().values().cloned().collect();
        for info in &mut sessions {
            if let Ok(bytes) = std::fs::read(meta_path(&self.holders, &info.name))
                && let Ok(now) = serde_json::from_slice::<SessionInfo>(&bytes)
                && now.holder_pid == info.holder_pid
            {
                (info.cols, info.rows) = (now.cols, now.rows);
            }
        }
        sessions
    }

    /// Drops sessions whose holder has exited (it removes its own files).
    fn prune(&self) {
        let holders = self.holders.clone();
        self.lock()
            .retain(|name, info| alive(info.holder_pid) && socket_path(&holders, name).exists());
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, SessionInfo>> {
        // A panic while holding it leaves a plain map behind; keep going.
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }
}
