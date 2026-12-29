//! The projects' own settings zettyd follows, from the app's
//! `project-settings.json` (its support folder, `ZETTY_APP_SUPPORT_DIR`
//! when set): each project's environment and whether it auto-hibernates.
//! A project is looked up as the app keys it: Home under its sentinel,
//! any other by its canonical root. Where the file has an entry, it wins;
//! where it has none, what the app sent with the project counts (an app
//! of the previous release says it no other way). Looked at again on
//! every lookup (a stat; read only when it changed), so a pane started
//! right after the app saves gets the saved values; never written here.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use zetty_config::files::{Paths, ProjectSettingsStore, canonical_key};
use zetty_config::project::{HOME_KEY, ProjectSettings, ProjectSettingsFile};
use zetty_model::Project;

/// What a read saw of the file: its time and size, none when absent.
type Stamp = Option<(SystemTime, u64)>;

pub struct ProjectSettingsView {
    store: ProjectSettingsStore,
    home: PathBuf,
    current: RwLock<(Stamp, ProjectSettingsFile)>,
}

impl ProjectSettingsView {
    /// The file at `paths`.
    pub fn open(paths: &Paths) -> Arc<ProjectSettingsView> {
        let store = ProjectSettingsStore {
            dir: paths.app_support.clone(),
        };
        let current = (stamp(&store), store.load());
        Arc::new(ProjectSettingsView {
            store,
            home: paths.home.clone(),
            current: RwLock::new(current),
        })
    }

    fn refresh(&self) {
        let now = stamp(&self.store);
        let seen = self.current.read().unwrap_or_else(|e| e.into_inner()).0;
        if now != seen {
            let file = self.store.load();
            *self.current.write().unwrap_or_else(|e| e.into_inner()) = (now, file);
        }
    }

    /// The file's entry for `project`, none when it has none.
    fn entry(&self, project: &Project) -> Option<ProjectSettings> {
        self.refresh();
        let key = if project.home {
            HOME_KEY.to_owned()
        } else {
            canonical_key(&project.root, &self.home)
        };
        let current = self.current.read().unwrap_or_else(|e| e.into_inner());
        current.1.get(&key).cloned()
    }

    /// The project's environment from the file, none when the file has no
    /// entry for it.
    pub fn env_for(&self, project: &Project) -> Option<BTreeMap<String, String>> {
        let env = self.entry(project)?.env.unwrap_or_default();
        Some(zetty_model::env::sanitized(&env))
    }

    /// Whether the project auto-hibernates, from the file; none when the
    /// file has no entry for it.
    pub fn auto_hibernate_for(&self, project: &Project) -> Option<bool> {
        Some(self.entry(project)?.auto_hibernate.unwrap_or(true))
    }

    /// The environment a pane of `project` starts with.
    pub fn env(&self, project: &Project) -> BTreeMap<String, String> {
        self.env_for(project).unwrap_or_else(|| project.env.clone())
    }

    /// Whether `project` is kept from auto-hibernating.
    pub fn auto_disabled(&self, project: &Project) -> bool {
        self.auto_hibernate_for(project)
            .map_or(project.auto_hibernate == Some(false), |on| !on)
    }
}

fn stamp(store: &ProjectSettingsStore) -> Stamp {
    let meta = std::fs::metadata(store.path()).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}
