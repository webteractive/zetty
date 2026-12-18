//! The sessions the supervisor knows: found by scanning the holders directory
//! at start, added as it creates them, dropped once their holder is gone.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use zetty_proto::local::{meta_path, socket_path};
use zetty_proto::{Msg, SessionInfo, valid_name};

use crate::client::Conn;

/// How long a holder has to answer during the start-up scan.
pub const SCAN_TIMEOUT: Duration = Duration::from_secs(1);

pub struct Registry {
    holders: PathBuf,
    sessions: Mutex<BTreeMap<String, SessionInfo>>,
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks the process exists.
    pid > 0 && unsafe { libc::kill(pid, 0) } == 0
}

/// One request to a holder, with a reply deadline.
pub fn holder_call(holders: &Path, name: &str, msg: Msg, timeout: Duration) -> io::Result<Msg> {
    let mut conn = Conn::connect(&socket_path(holders, name), "zettyd")?;
    conn.set_timeout(Some(timeout))?;
    conn.request(msg)
}

fn remove_files(holders: &Path, name: &str) {
    let _ = std::fs::remove_file(socket_path(holders, name));
    let _ = std::fs::remove_file(meta_path(holders, name));
}

impl Registry {
    pub fn new(holders: PathBuf) -> Registry {
        Registry {
            holders,
            sessions: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn holders(&self) -> &Path {
        &self.holders
    }

    /// Registers every holder that answers; removes the files of those that
    /// do not (killed, or gone with a reboot).
    pub fn scan(&self) -> io::Result<()> {
        let mut names = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(&self.holders)? {
            let path = entry?.path();
            let (Some(stem), Some(ext)) =
                (path.file_stem().and_then(|s| s.to_str()), path.extension())
            else {
                continue;
            };
            if (ext == "json" || ext == "sock") && valid_name(stem) {
                names.insert(stem.to_owned());
            }
        }
        for name in names {
            match holder_call(&self.holders, &name, Msg::Info, SCAN_TIMEOUT) {
                Ok(Msg::InfoReply(info)) if info.name == name => self.insert(info),
                _ => remove_files(&self.holders, &name),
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

    /// The session, if its holder is still there.
    pub fn get(&self, name: &str) -> Option<SessionInfo> {
        self.prune();
        self.lock().get(name).cloned()
    }

    /// Every live session, sorted by name.
    pub fn list(&self) -> Vec<SessionInfo> {
        self.prune();
        self.lock().values().cloned().collect()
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
