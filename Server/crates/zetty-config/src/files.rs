//! The files the app keeps, read and written as it did: the config file
//! and its watch, project settings, the repo's `.zetty/project.json`, the
//! default layout template and the startup-command approvals. zettyd only
//! ever reads the config file (C7).

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::app_config::{AppConfig, DEFAULT_FILE};
use crate::json::to_swift_pretty;
use crate::layout::LayoutTemplate;
use crate::project::{HOME_KEY, ProjectSettingsFile};
use crate::trust::StartupCommandTrust;

/// Where the files are (C8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub config_file: PathBuf,
    pub app_support: PathBuf,
    /// The user's home, for `~` in a project root.
    pub home: PathBuf,
}

impl Paths {
    /// The config file: ZETTY_CONFIG_FILE, else $XDG_CONFIG_HOME/zetty/config,
    /// else ~/.config/zetty/config, as the app has always looked. The app's
    /// files: ZETTY_APP_SUPPORT_DIR, else Application Support (macOS) or
    /// $XDG_DATA_HOME/zetty, ~/.local/share/zetty (Linux), under a test
    /// copy's ZETTY_APP_HOME when one is set.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Paths {
        let set = |name: &str| env(name).filter(|v| !v.is_empty());
        let home = PathBuf::from(set("HOME").unwrap_or_else(|| "/".into()));
        let config_file = match (set("ZETTY_CONFIG_FILE"), set("XDG_CONFIG_HOME")) {
            (Some(file), _) => PathBuf::from(file),
            (None, Some(xdg)) => Path::new(&xdg).join("zetty/config"),
            (None, None) => home.join(".config/zetty/config"),
        };
        let app_home = set("ZETTY_APP_HOME").map_or_else(|| home.clone(), PathBuf::from);
        let app_support = match set("ZETTY_APP_SUPPORT_DIR") {
            Some(dir) => PathBuf::from(dir),
            None if cfg!(target_os = "macos") => app_home.join("Library/Application Support/zetty"),
            None => match set("XDG_DATA_HOME") {
                Some(data) => Path::new(&data).join("zetty"),
                None => app_home.join(".local/share/zetty"),
            },
        };
        Paths {
            config_file,
            app_support,
            home,
        }
    }

    /// From this process's environment.
    pub fn current() -> Paths {
        Paths::from_env(&|name| std::env::var(name).ok())
    }
}

/// Who a written file is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// The app's own files (env values, approvals, the default layout): the
    /// file is 0600 and a folder made for it 0700.
    Private,
    /// The user's or the repo's file: it keeps the mode it has, a new one
    /// gets the usual 0666 less the umask.
    Keep,
}

/// Writes `bytes` to `path` whole or not at all: a file of its own beside
/// it (made new, so a link planted at its name is never written through),
/// flushed to disk, then renamed over `path`. The folder is made first.
pub fn write_atomic(path: &Path, bytes: &[u8], access: Access) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match access {
        Access::Private => fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?,
        Access::Keep => fs::create_dir_all(dir)?,
    }
    // An existing file's mode, set outright below (past the umask); a new
    // file gets its default through the umask like any other.
    let kept = match access {
        Access::Private => None,
        Access::Keep => fs::metadata(path)
            .ok()
            .map(|m| m.permissions().mode() & 0o777),
    };
    let mode = match access {
        Access::Private => 0o600,
        Access::Keep => kept.unwrap_or(0o666),
    };
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let (tmp, mut file) = (0..64)
        .find_map(|_| {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let tmp = dir.join(format!(
                ".{name}.{}-{nanos:08x}-{n}.tmp",
                std::process::id()
            ));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&tmp)
            {
                Ok(file) => Some(Ok((tmp, file))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(e)),
            }
        })
        .unwrap_or_else(|| {
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "no free temporary name",
            ))
        })?;
    let written = (|| {
        file.write_all(bytes)?;
        // The umask may have narrowed a mode being kept.
        if let Some(kept) = kept {
            file.set_permissions(fs::Permissions::from_mode(kept))?;
        }
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    match written {
        Ok(()) => {
            // The rename is durable once the folder is; best-effort.
            let _ = fs::File::open(dir).and_then(|d| d.sync_all());
            Ok(())
        }
        Err(e) => {
            // Ours: made new above.
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_json<T: Serialize>(path: &Path, value: &T, access: Access) -> io::Result<()> {
    let value = serde_json::to_value(value).map_err(io::Error::other)?;
    write_atomic(path, to_swift_pretty(&value).as_bytes(), access)
}

// MARK: - The config file

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigFile {
    pub path: PathBuf,
}

impl ConfigFile {
    /// The settings and the text they came from. A missing or unreadable
    /// file is the defaults; nothing is ever written (zettyd, C7).
    pub fn load(&self) -> (AppConfig, Option<String>) {
        match fs::read_to_string(&self.path) {
            Ok(text) => (AppConfig::parse(&text), Some(text)),
            Err(_) => (AppConfig::default(), None),
        }
    }

    /// `load`, writing the documented starter file first when there is no
    /// file at all (the app; `zetty-rs config set`). Best-effort: a home it
    /// cannot write to still gets the defaults.
    pub fn load_or_seed(&self) -> (AppConfig, Option<String>) {
        let loaded = self.load();
        if loaded.1.is_none() && fs::symlink_metadata(&self.path).is_err() {
            let _ = write_atomic(&self.path, DEFAULT_FILE.as_bytes(), Access::Keep);
        }
        loaded
    }

    /// Writes `config` in the file's documented form.
    pub fn save(&self, config: &AppConfig) -> io::Result<()> {
        write_atomic(&self.path, config.render().as_bytes(), Access::Keep)
    }

    fn modified(&self) -> Option<SystemTime> {
        fs::metadata(&self.path).and_then(|m| m.modified()).ok()
    }
}

/// Why a commit did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Commit {
    /// The file changed since the plan was made: plan again.
    Stale,
    Io(String),
}

struct Current {
    seq: u64,
    config: AppConfig,
    modified: Option<SystemTime>,
}

struct Watch {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}

/// Told the seq and settings of an outside change.
type Changed = Arc<dyn Fn(u64, AppConfig) + Send + Sync>;

/// The config file and what it holds now, with a seq that moves on every
/// load, save and outside change: a change planned against an older seq is
/// stale (C6). An outside change is found by polling the file's time
/// (`watch`), which survives editors that save by replacing the file.
pub struct ConfigService {
    file: ConfigFile,
    current: Mutex<Current>,
    watch: Mutex<Option<Watch>>,
    /// The watch's callback: any outside change is reported through it,
    /// whoever found it (the watch, a reload or a commit).
    changed: Mutex<Option<Changed>>,
}

impl ConfigService {
    /// `seed`: write the starter file when there is none (never in zettyd).
    pub fn open(file: ConfigFile, seed: bool) -> Arc<ConfigService> {
        let (config, _) = if seed {
            file.load_or_seed()
        } else {
            file.load()
        };
        let modified = file.modified();
        Arc::new(ConfigService {
            file,
            current: Mutex::new(Current {
                seq: 1,
                config,
                modified,
            }),
            watch: Mutex::new(None),
            changed: Mutex::new(None),
        })
    }

    pub fn file(&self) -> &ConfigFile {
        &self.file
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Current> {
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn current(&self) -> (u64, AppConfig) {
        let current = self.lock();
        (current.seq, current.config.clone())
    }

    /// Re-reads the file when its time moved; the new seq and settings, or
    /// none when nothing changed. Called with the lock held.
    fn refresh(&self, current: &mut Current) -> Option<(u64, AppConfig)> {
        let modified = self.file.modified();
        if modified == current.modified {
            return None;
        }
        current.modified = modified;
        current.config = self.file.load().0;
        current.seq += 1;
        Some((current.seq, current.config.clone()))
    }

    /// Reports an outside change found (`seen`), off the lock.
    fn report(&self, seen: Option<(u64, AppConfig)>) {
        let Some((seq, config)) = seen else {
            return;
        };
        let changed = self
            .changed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(changed) = changed {
            changed(seq, config);
        }
    }

    /// The file read again now: written with the starter text first when
    /// `seed` and there is none. The seq moves only when the file did, and
    /// a change found is reported as the watch would.
    pub fn reload(&self, seed: bool) -> (u64, AppConfig) {
        let mut current = self.lock();
        if seed && fs::symlink_metadata(&self.file.path).is_err() {
            let _ = write_atomic(&self.file.path, DEFAULT_FILE.as_bytes(), Access::Keep);
        }
        let seen = self.refresh(&mut current);
        let now = (current.seq, current.config.clone());
        drop(current);
        self.report(seen);
        now
    }

    #[doc(hidden)]
    pub fn while_locked<R>(&self, f: impl FnOnce() -> R) -> R {
        let _current = self.lock();
        f()
    }

    /// Saves `config` if nothing changed since `seq` was read; the new seq.
    pub fn commit(&self, config: &AppConfig, seq: u64) -> Result<u64, Commit> {
        let mut current = self.lock();
        // An edit the watch has not reported yet makes the plan stale too,
        // and is reported here.
        let seen = self.refresh(&mut current);
        if seen.is_some() {
            drop(current);
            self.report(seen);
            return Err(Commit::Stale);
        }
        if seq != current.seq {
            return Err(Commit::Stale);
        }
        self.file
            .save(config)
            .map_err(|e| Commit::Io(e.to_string()))?;
        current.config = config.clone();
        current.modified = self.file.modified();
        current.seq += 1;
        Ok(current.seq)
    }

    /// Polls the file's time every `every`; an outside change re-reads it
    /// and calls `changed` (off the lock). The service's own saves are not
    /// reported. Replaces a watch already running.
    pub fn watch(
        self: &Arc<Self>,
        every: Duration,
        changed: Box<dyn Fn(u64, AppConfig) + Send + Sync>,
    ) {
        self.stop();
        *self.changed.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::from(changed));
        let (stop, stopped) = mpsc::channel();
        let service: Weak<ConfigService> = Arc::downgrade(self);
        let thread = std::thread::Builder::new()
            .name("zetty-config-watch".into())
            .spawn(move || {
                while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(every) {
                    let Some(service) = service.upgrade() else {
                        return;
                    };
                    let seen = service.refresh(&mut service.lock());
                    service.report(seen);
                }
            });
        if let Ok(thread) = thread {
            *self.watch.lock().unwrap_or_else(|e| e.into_inner()) = Some(Watch { stop, thread });
        }
    }

    /// Ends the watch and waits for its thread.
    pub fn stop(&self) {
        // Nothing is reported once stopped, by the watch or anyone else.
        *self.changed.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let watch = self.watch.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(watch) = watch {
            let _ = watch.stop.send(());
            if watch.thread.thread().id() != std::thread::current().id() {
                let _ = watch.thread.join();
            }
        }
    }
}

impl Drop for ConfigService {
    fn drop(&mut self) {
        // The thread holds only a weak reference: it ends at its next poll.
        if let Some(watch) = self
            .watch
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = watch.stop.send(());
        }
    }
}

// MARK: - Project settings

/// The settings key for a project root, as the app makes it: `~` expanded,
/// `.` and `..` folded away, links resolved as far as the path exists, no
/// trailing slash, and Foundation's rule for `/private` (a path under
/// /private/tmp or /private/var is named by its short form). Home's key
/// passes through.
pub fn canonical_key(root: &str, home: &Path) -> String {
    if root == HOME_KEY {
        return HOME_KEY.into();
    }
    let home = home.to_string_lossy();
    let expanded = if root == "~" {
        home.to_string()
    } else if let Some(rest) = root.strip_prefix("~/") {
        format!("{}/{rest}", home.trim_end_matches('/'))
    } else {
        root.to_owned()
    };
    let resolved = resolve_links(&fold(Path::new(&expanded)));
    strip_private(&resolved).to_string_lossy().into_owned()
}

/// `.` and `..` folded away textually, as a standardized file URL does.
fn fold(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() || out.as_os_str().is_empty() {
                    out.push("/");
                }
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        out
    }
}

/// Links resolved in the longest part of `path` that exists; the rest is
/// kept as written.
fn resolve_links(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(real) = fs::canonicalize(&existing) {
            let mut out = real;
            out.extend(rest.iter().rev());
            return out;
        }
        match (
            existing.file_name().map(|n| n.to_os_string()),
            existing.parent(),
        ) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// `/private/x/…` named `/x/…` when `/x` is there (the system's /tmp, /var
/// and /etc are links into /private).
fn strip_private(path: &Path) -> PathBuf {
    let Ok(rest) = path.strip_prefix("/private") else {
        return path.to_path_buf();
    };
    let short = Path::new("/").join(rest);
    let top = rest.components().next().map(|c| Path::new("/").join(c));
    if top.is_some_and(|top| fs::symlink_metadata(top).is_ok()) {
        short
    } else {
        path.to_path_buf()
    }
}

/// `project-settings.json` in the app's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectSettingsStore {
    pub dir: PathBuf,
}

impl ProjectSettingsStore {
    pub fn path(&self) -> PathBuf {
        self.dir.join("project-settings.json")
    }

    /// Any failure reads as empty: a bad settings file must never stop the
    /// app opening.
    pub fn load(&self) -> ProjectSettingsFile {
        fs::read_to_string(self.path())
            .map(|t| ProjectSettingsFile::read(&t))
            .unwrap_or_default()
    }

    pub fn save(&self, file: &ProjectSettingsFile) -> io::Result<()> {
        write_atomic(&self.path(), file.to_json().as_bytes(), Access::Private)
    }
}

// MARK: - The repo's project file

/// The largest `.zetty/project.json` read; a real one is a few kilobytes.
pub const PROJECT_FILE_MAX: u64 = 1 << 20;

/// `.zetty/project.json`: only what can be shared — a layout, a startup
/// command and the NAMES of env variables. It has no field for values, so
/// a hand-written one is dropped on read and never written back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFile {
    #[serde(default = "schema_one")]
    pub schema_version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_template: Option<LayoutTemplate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_names: Option<Vec<String>>,
}

fn schema_one() -> i64 {
    1
}

impl Default for ProjectFile {
    fn default() -> Self {
        ProjectFile {
            schema_version: 1,
            layout_template: None,
            startup_command: None,
            env_names: None,
        }
    }
}

fn project_file_path(root: &Path) -> PathBuf {
    root.join(".zetty/project.json")
}

/// The repo's file, or none when it is missing or unreadable. It is someone
/// else's file, so only a regular file (a link to one is fine) of at most
/// `PROJECT_FILE_MAX` bytes is read: a link to /dev/zero would read forever.
pub fn load_project_file(root: &Path) -> Option<ProjectFile> {
    let path = fs::canonicalize(project_file_path(root)).ok()?;
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > PROJECT_FILE_MAX {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .ok()?
        .take(PROJECT_FILE_MAX + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > PROJECT_FILE_MAX {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// Writes the file, making `.zetty/`. The repo is someone else's: a
/// `.zetty` that is a link (or not a folder) is refused, so a save never
/// lands outside the repo.
pub fn save_project_file(root: &Path, file: &ProjectFile) -> io::Result<()> {
    let folder = root.join(".zetty");
    match fs::symlink_metadata(&folder) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
            return Err(io::Error::other(format!(
                "{} is not a folder (a link is not followed)",
                folder.display()
            )));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(&folder)?,
        Err(e) => return Err(e),
    }
    write_json(&project_file_path(root), file, Access::Keep)
}

// MARK: - The app's other files

/// The default layout (`layout-template.json`), used when a project's repo
/// file has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutTemplateStore {
    pub dir: PathBuf,
}

impl LayoutTemplateStore {
    fn path(&self) -> PathBuf {
        self.dir.join("layout-template.json")
    }

    /// None when missing or unreadable.
    pub fn load(&self) -> Option<LayoutTemplate> {
        read_json(&self.path())
    }

    pub fn save(&self, template: &LayoutTemplate) -> io::Result<()> {
        write_json(&self.path(), template, Access::Private)
    }
}

/// `startup-command-trust.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustStore {
    pub dir: PathBuf,
}

impl TrustStore {
    fn path(&self) -> PathBuf {
        self.dir.join("startup-command-trust.json")
    }

    /// Missing or unreadable: nothing approved, so Zetty asks again.
    pub fn load(&self) -> StartupCommandTrust {
        read_json(&self.path()).unwrap_or_default()
    }

    pub fn save(&self, trust: &StartupCommandTrust) -> io::Result<()> {
        write_json(&self.path(), trust, Access::Private)
    }
}
