//! What a hibernated pane needs to come back, in one shape both hosts
//! write: the app's keys (`HandoffRecord`'s `Codable` form, its 2001-based
//! `requestedAt` included, so an app that has not moved to the core reads
//! it) plus the login's `config`. Both older shapes load: the app's, and
//! zettyd's `{pane, project, agent{…}, requested_at}`.

use std::collections::BTreeSet;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use zetty_model::agents::{AgentInfo, Harness};

use crate::lines::WakeChoice;

/// Seconds from 1970 to 2001, the start of Foundation's `Date` reference.
pub const APPLE_EPOCH: f64 = 978_307_200.0;

#[derive(Clone, Debug, PartialEq)]
pub struct HandoffRecord {
    /// The pane it came from, as its host names it.
    pub surface: String,
    pub agent: Harness,
    pub session_id: String,
    pub cwd: Option<String>,
    /// The account the agent ran under, `@default` included; `None` reads
    /// as the pane's spawn account.
    pub account_id: Option<String>,
    /// The login's config folder; `None` for the default login.
    pub config: Option<String>,
    /// Seconds since 1970.
    pub requested_at: f64,
    /// The project it belongs to. A handoff outlives its pane: `None` is a
    /// record from before this was kept, owned by its pane.
    pub project: Option<String>,
    pub title: Option<String>,
    /// Set once the pane was woken with a line still to type, as chosen.
    pub wake: Option<WakeChoice>,
}

impl HandoffRecord {
    /// Waiting to be picked in `project`, whose panes are `panes`: its own,
    /// or (an older record) its pane's, and not on its way back already.
    pub fn is_waiting(&self, project: &str, panes: &BTreeSet<String>) -> bool {
        if self.wake.is_some() {
            return false;
        }
        match &self.project {
            Some(p) => p == project,
            None => panes.iter().any(|p| p.eq_ignore_ascii_case(&self.surface)),
        }
    }

    /// "Claude · Fix the importer", without what the harness drew in front
    /// of the title.
    pub fn label(&self) -> String {
        let who = match &self.agent {
            Harness::Claude => "Claude".to_owned(),
            Harness::Codex => "Codex".to_owned(),
            Harness::Other(n) => n.clone(),
        };
        let name = self
            .title
            .as_deref()
            .unwrap_or("")
            .trim_start_matches(|c: char| !c.is_alphanumeric());
        if name.is_empty() {
            who
        } else {
            format!("{who} · {name}")
        }
    }

    /// The conversation, as the transcript readers take it.
    pub fn agent_info(&self) -> AgentInfo {
        AgentInfo {
            harness: self.agent.clone(),
            session: self.session_id.clone(),
            cwd: self.cwd.clone(),
            config: self.config.clone(),
        }
    }
}

impl Serialize for HandoffRecord {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = Map::new();
        m.insert("surface".into(), self.surface.clone().into());
        m.insert("agent".into(), String::from(self.agent.clone()).into());
        m.insert("sessionID".into(), self.session_id.clone().into());
        // The app's field is not optional: none is written as "".
        m.insert("cwd".into(), self.cwd.clone().unwrap_or_default().into());
        let mut opt = |k: &str, v: &Option<String>| {
            if let Some(v) = v {
                m.insert(k.into(), v.clone().into());
            }
        };
        opt("accountID", &self.account_id);
        opt("config", &self.config);
        opt("project", &self.project);
        opt("title", &self.title);
        m.insert(
            "requestedAt".into(),
            (self.requested_at - APPLE_EPOCH).into(),
        );
        if let Some(w) = self.wake {
            m.insert(
                "wake".into(),
                serde_json::to_value(w).map_err(serde::ser::Error::custom)?,
            );
        }
        Value::Object(m).serialize(s)
    }
}

impl<'de> Deserialize<'de> for HandoffRecord {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<HandoffRecord, D::Error> {
        use serde::de::Error;
        let v = Value::deserialize(d)?;
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        let some = |o: Option<String>| o.filter(|x| !x.is_empty());
        if let Some(surface) = s(&v, "surface") {
            let agent = s(&v, "agent").ok_or_else(|| D::Error::missing_field("agent"))?;
            let wake = match v.get("wake") {
                None | Some(Value::Null) => None,
                Some(w) => Some(serde_json::from_value(w.clone()).map_err(D::Error::custom)?),
            };
            return Ok(HandoffRecord {
                surface,
                agent: Harness::from(agent),
                session_id: s(&v, "sessionID")
                    .ok_or_else(|| D::Error::missing_field("sessionID"))?,
                cwd: some(s(&v, "cwd")),
                account_id: s(&v, "accountID"),
                config: some(s(&v, "config")),
                requested_at: v
                    .get("requestedAt")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| D::Error::missing_field("requestedAt"))?
                    + APPLE_EPOCH,
                project: s(&v, "project"),
                title: s(&v, "title"),
                wake,
            });
        }
        // zettyd's own, before one shape.
        let pane = s(&v, "pane").ok_or_else(|| D::Error::missing_field("surface"))?;
        let agent: AgentInfo = serde_json::from_value(
            v.get("agent")
                .cloned()
                .ok_or_else(|| D::Error::missing_field("agent"))?,
        )
        .map_err(D::Error::custom)?;
        Ok(HandoffRecord {
            surface: pane,
            agent: agent.harness,
            session_id: agent.session,
            cwd: some(agent.cwd),
            account_id: None,
            config: some(agent.config),
            requested_at: v.get("requested_at").and_then(Value::as_f64).unwrap_or(0.0),
            project: s(&v, "project"),
            title: s(&v, "title"),
            wake: None,
        })
    }
}

/// A folder of records, one file per pane: `<dir>/<surface>.json`.
#[derive(Clone, Debug)]
pub struct RecordStore {
    pub dir: PathBuf,
}

impl RecordStore {
    fn path(&self, pane: &str) -> PathBuf {
        self.dir.join(format!("{pane}.json"))
    }

    /// Written whole or not at all, private to its owner: a record names
    /// the conversation and the login.
    pub fn save(&self, r: &HandoffRecord) -> io::Result<()> {
        if r.surface.is_empty() || r.surface.contains(['/', '\0']) || r.surface.starts_with('.') {
            return Err(io::Error::other("not a pane id"));
        }
        std::fs::create_dir_all(&self.dir)?;
        std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700))?;
        let bytes = serde_json::to_vec_pretty(r).map_err(io::Error::other)?;
        let path = self.path(&r.surface);
        let tmp = path.with_extension("json.tmp");
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
        }
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&tmp, &path)
    }

    pub fn load(&self, pane: &str) -> Option<HandoffRecord> {
        if pane.contains('/') {
            return None;
        }
        let bytes = std::fs::read(self.path(pane)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Every record that reads, in file-name order.
    pub fn all(&self) -> Vec<HandoffRecord> {
        let Ok(dir) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut names: Vec<PathBuf> = dir
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        names.sort();
        names
            .iter()
            .filter_map(|p| serde_json::from_slice(&std::fs::read(p).ok()?).ok())
            .collect()
    }

    pub fn remove(&self, pane: &str) {
        if pane.contains('/') {
            return;
        }
        let path = self.path(pane);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("json.bak"));
    }

    /// Removes every record `keep` says no to.
    pub fn sweep(&self, keep: &dyn Fn(&HandoffRecord) -> bool) {
        for r in self.all() {
            if !keep(&r) {
                self.remove(&r.surface);
            }
        }
    }
}
