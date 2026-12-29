//! The config core as the app asks it, in JSON (`ConfigRequest`). Pure
//! requests take what they need in the request and touch no file and no
//! lock, so the app may call them on its main thread; the rest read and
//! write the files and belong off it (`ConfigCore`).

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::app_config::{AppConfig, GhosttyDirective};
use crate::app_editor::{Checks, Planned};
use crate::descriptors::{Context, DescriptorInfo, app_descriptors};
use crate::files::{
    Commit, ConfigFile, ConfigService, LayoutTemplateStore, Paths, ProjectSettingsStore,
    TrustStore, canonical_key, load_project_file, save_project_file,
};
use crate::layout::{
    LayoutSource, LayoutTemplate, ResolvedLayout, TemplateCommand, capture, resolve_dirs,
    startup_commands, status_line,
};
use crate::project::{
    HOME_KEY, ProjectSettings, ProjectSettingsFile, ResolvedProjectSettings, resolve,
};
use crate::project_editor::{ProjectAction, ProjectConfigState, project_descriptors};
use crate::report::{Action, ConfigCommand, ConfigReport, ProjectRef};
use crate::seams::{ConfigEvents, Window};
use crate::value::SettingValue;
use crate::{app_editor, project_editor};

/// What the app reads from a config besides its fields, worked out once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Derived {
    pub ghostty_directives: Vec<GhosttyDirective>,
    pub ghostty_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    pub binding_lines_text: String,
    /// Every app setting as `zetty config` reads it.
    pub values: BTreeMap<String, SettingValue>,
    pub home_path_resolved: String,
}

/// The config file's settings at one seq.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConfigSnapshot {
    pub seq: u64,
    pub config: AppConfig,
    pub derived: Derived,
}

pub fn snapshot(seq: u64, config: AppConfig, home: &str) -> ConfigSnapshot {
    let derived = Derived {
        ghostty_directives: config.ghostty_directives(),
        ghostty_text: config.ghostty_text(),
        prefix: config.prefix_value().map(str::to_owned),
        binding_lines_text: config.binding_lines_text(),
        values: app_descriptors()
            .iter()
            .map(|d| (d.key.to_string(), (d.read)(&config)))
            .collect(),
        home_path_resolved: config.resolved_home_path(home),
    };
    ConfigSnapshot {
        seq,
        config,
        derived,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigRequest {
    // Pure: no file, no lock.
    /// Every setting's descriptor, app and project.
    Describe,
    ReportConfig {
        config: AppConfig,
        #[serde(default)]
        all: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    ResolveProject {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settings: Option<ProjectSettings>,
        fallback_name: String,
        global: AppConfig,
    },
    ReportProject {
        state: ProjectConfigState,
        project: ProjectRef,
        #[serde(default)]
        all: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default)]
        palette: Vec<String>,
    },
    PlanProjectEdit {
        command: ConfigCommand,
        state: ProjectConfigState,
        context: Context,
    },
    /// What `zetty-home-path` stores for a folder picked as Home's.
    HomePathValue {
        path: String,
        home: String,
    },
    CaptureLayout {
        template: LayoutTemplate,
        root: String,
    },
    SanitizeEnv {
        env: BTreeMap<String, String>,
    },
    /// The Settings window's Ghostty editor text, read line by line as
    /// the file parser would: the terminal lines kept, the rest named.
    GhosttyLines {
        text: String,
    },
    // Service: the files, off the main thread.
    /// The config file now (written with the starter text when missing).
    LoadConfig,
    PlanConfigEdit {
        command: ConfigCommand,
        context: Context,
    },
    /// Saves a planned config if the file has not changed since `seq`.
    CommitConfig {
        config: AppConfig,
        seq: u64,
    },
    /// Sets keys that need no check of the app's (a runtime change, a
    /// Settings control), planned and saved in one go.
    SetValues {
        values: Vec<(String, String)>,
        context: Context,
    },
    LoadProjectSettings,
    SaveProjectSettings {
        root: String,
        #[serde(default)]
        is_home: bool,
        settings: ProjectSettings,
    },
    /// The project's layout (its repo file's, else the default), folders
    /// made absolute, with its startup commands and the Layout row's words.
    ResolveLayout {
        root: String,
    },
    /// A template given here (a moved project's), its folders made absolute
    /// against `root` as `ResolveLayout` makes a file's.
    ResolveTemplate {
        template: LayoutTemplate,
        root: String,
        source: LayoutSource,
    },
    /// Captures (Some) or clears (None) the layout in the repo's file.
    WriteRepoLayout {
        root: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        template: Option<LayoutTemplate>,
    },
    /// Whether to run a template's startup commands: a repo's new or changed
    /// ones are asked about in the window, and the answer waited for.
    ApproveCommands {
        key: String,
        project_name: String,
        source: LayoutSource,
        commands: Vec<TemplateCommand>,
    },
    WindowAnswer {
        ask: u64,
        answer: WindowAnswer,
    },
}

impl ConfigRequest {
    /// Every request's `type`, so a caller can tell them from the agent core's.
    pub const TYPES: &'static [&'static str] = &[
        "describe",
        "report_config",
        "resolve_project",
        "report_project",
        "plan_project_edit",
        "home_path_value",
        "capture_layout",
        "sanitize_env",
        "ghostty_lines",
        "load_config",
        "plan_config_edit",
        "commit_config",
        "set_values",
        "load_project_settings",
        "save_project_settings",
        "resolve_layout",
        "resolve_template",
        "write_repo_layout",
        "approve_commands",
        "window_answer",
    ];

    /// Answered without a file or a lock: safe on the main thread.
    pub fn is_pure(&self) -> bool {
        matches!(
            self,
            ConfigRequest::Describe
                | ConfigRequest::ReportConfig { .. }
                | ConfigRequest::ResolveProject { .. }
                | ConfigRequest::ReportProject { .. }
                | ConfigRequest::PlanProjectEdit { .. }
                | ConfigRequest::HomePathValue { .. }
                | ConfigRequest::CaptureLayout { .. }
                | ConfigRequest::SanitizeEnv { .. }
                | ConfigRequest::GhosttyLines { .. }
        )
    }

    fn type_name(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v["type"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigReply {
    Descriptors {
        app: Vec<DescriptorInfo>,
        project: Vec<DescriptorInfo>,
    },
    Report {
        report: ConfigReport,
    },
    ResolvedProject {
        resolved: ResolvedProjectSettings,
    },
    ProjectPlanned {
        settings: ProjectSettings,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<ProjectAction>,
        message: String,
    },
    HomePath {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
    Layout {
        template: LayoutTemplate,
    },
    Env {
        env: BTreeMap<String, String>,
    },
    GhosttyLines {
        directives: Vec<GhosttyDirective>,
        issues: Vec<String>,
    },
    Config {
        snapshot: ConfigSnapshot,
    },
    /// Run `planned.checks`, then `commit_config` with `seq`.
    ConfigPlanned {
        planned: Planned,
        seq: u64,
    },
    Refused {
        message: String,
    },
    /// The file changed since the plan: plan again.
    Stale,
    ProjectSettings {
        file: ProjectSettingsFile,
    },
    LayoutResolved {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolved: Option<ResolvedLayout>,
        commands: Vec<TemplateCommand>,
        status: String,
    },
    Approval {
        run: bool,
    },
    Done,
    Error {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigEvent {
    /// An edit made outside the app, which the watch saw.
    ConfigChanged { snapshot: ConfigSnapshot },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WindowRequest {
    /// Run a repo's startup commands? Show every one, as typed.
    TrustCommands {
        project_name: String,
        commands: Vec<TemplateCommand>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WindowAnswer {
    Trust { run: bool },
}

fn refused(refusal: crate::value::SettingRefusal) -> ConfigReply {
    ConfigReply::Refused { message: refusal.0 }
}

/// A pure request answered; a service request is an error here.
pub fn pure(request: ConfigRequest) -> ConfigReply {
    match request {
        ConfigRequest::Describe => ConfigReply::Descriptors {
            app: app_descriptors().iter().map(|d| d.info()).collect(),
            project: project_descriptors().iter().map(|d| d.info()).collect(),
        },
        ConfigRequest::ReportConfig { config, all, key } => {
            match app_editor::report(&config, all, key.as_deref()) {
                Ok(report) => ConfigReply::Report { report },
                Err(e) => refused(e),
            }
        }
        ConfigRequest::ResolveProject {
            settings,
            fallback_name,
            global,
        } => ConfigReply::ResolvedProject {
            resolved: resolve(settings.as_ref(), &fallback_name, &global),
        },
        ConfigRequest::ReportProject {
            state,
            project,
            all,
            key,
            palette,
        } => match project_editor::report(&state, &project, all, key.as_deref(), &palette) {
            Ok(report) => ConfigReply::Report { report },
            Err(e) => refused(e),
        },
        ConfigRequest::PlanProjectEdit {
            command,
            state,
            context,
        } => match project_editor::apply(&command, &state, &context) {
            Ok((settings, action, message)) => ConfigReply::ProjectPlanned {
                settings,
                action,
                message,
            },
            Err(e) => refused(e),
        },
        ConfigRequest::HomePathValue { path, home } => ConfigReply::HomePath {
            value: AppConfig::home_path_value(&path, &home),
        },
        ConfigRequest::CaptureLayout { template, root } => ConfigReply::Layout {
            template: capture(&template, &root),
        },
        ConfigRequest::GhosttyLines { text } => {
            let (config, issues) =
                crate::app_editor::setting_ghostty_directives(&AppConfig::default(), &text);
            ConfigReply::GhosttyLines {
                directives: config.ghostty,
                issues,
            }
        }
        ConfigRequest::SanitizeEnv { env } => ConfigReply::Env {
            env: zetty_model::env::sanitized(&env),
        },
        other => ConfigReply::Error {
            message: format!(
                "{} reads or writes the files: send it through the core, off the main thread",
                other.type_name()
            ),
        },
    }
}

/// The app's config core: the config file and its watch, the app's other
/// files, and the window it asks in.
pub struct ConfigCore {
    home: String,
    service: Arc<ConfigService>,
    settings: ProjectSettingsStore,
    trust: TrustStore,
    layouts: LayoutTemplateStore,
    /// One read-modify-write of the app's JSON files at a time.
    files: Mutex<()>,
    window: Arc<dyn Window>,
    asks: Mutex<HashMap<u64, mpsc::Sender<bool>>>,
    next_ask: AtomicU64,
    closed: AtomicBool,
}

/// How often the watch looks at the config file.
pub const WATCH_EVERY: Duration = Duration::from_secs(1);

impl ConfigCore {
    /// Opens the files at `paths` and starts the watch, whose outside edits
    /// go to `events`. Nothing is written until asked.
    pub fn open(
        paths: Paths,
        window: Arc<dyn Window>,
        events: Arc<dyn ConfigEvents>,
    ) -> ConfigCore {
        let home = paths.home.to_string_lossy().into_owned();
        let service = ConfigService::open(
            ConfigFile {
                path: paths.config_file,
            },
            false,
        );
        let watch_home = home.clone();
        service.watch(
            WATCH_EVERY,
            Box::new(move |seq, config| {
                events.emit(ConfigEvent::ConfigChanged {
                    snapshot: snapshot(seq, config, &watch_home),
                })
            }),
        );
        ConfigCore {
            home,
            service,
            settings: ProjectSettingsStore {
                dir: paths.app_support.clone(),
            },
            trust: TrustStore {
                dir: paths.app_support.clone(),
            },
            layouts: LayoutTemplateStore {
                dir: paths.app_support,
            },
            files: Mutex::new(()),
            window,
            asks: Mutex::new(HashMap::new()),
            next_ask: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        }
    }

    pub fn call(&self, request: ConfigRequest) -> ConfigReply {
        if request.is_pure() {
            return pure(request);
        }
        match request {
            ConfigRequest::LoadConfig => {
                let (seq, config) = self.service.reload(true);
                ConfigReply::Config {
                    snapshot: snapshot(seq, config, &self.home),
                }
            }
            ConfigRequest::PlanConfigEdit { command, context } => {
                let (seq, config) = self.service.current();
                match app_editor::plan(&command, &config, &context) {
                    Ok(planned) => ConfigReply::ConfigPlanned { planned, seq },
                    Err(e) => refused(e),
                }
            }
            ConfigRequest::CommitConfig { config, seq } => self.commit(config, seq),
            ConfigRequest::SetValues { values, context } => self.set_values(&values, &context),
            ConfigRequest::LoadProjectSettings => ConfigReply::ProjectSettings {
                file: self.settings.load(),
            },
            ConfigRequest::SaveProjectSettings {
                root,
                is_home,
                settings,
            } => {
                let key = if is_home {
                    HOME_KEY.to_owned()
                } else {
                    canonical_key(&root, Path::new(&self.home))
                };
                let _files = self.lock_files();
                let mut file = self.settings.load();
                file.set(&key, settings);
                match self.settings.save(&file) {
                    Ok(()) => ConfigReply::ProjectSettings { file },
                    Err(e) => ConfigReply::Error {
                        message: format!("project settings not saved: {e}"),
                    },
                }
            }
            ConfigRequest::ResolveLayout { root } => self.resolve_layout(&root),
            ConfigRequest::ResolveTemplate {
                template,
                root,
                source,
            } => resolved_layout(template, source, &root),
            ConfigRequest::WriteRepoLayout { root, template } => {
                let root = Path::new(&root);
                let existing = load_project_file(root);
                // Clearing where there is no file: nothing to clear, and no
                // untracked file is left in the repo.
                if template.is_none() && existing.is_none() {
                    return ConfigReply::Done;
                }
                let mut file = existing.unwrap_or_default();
                file.layout_template = template;
                match save_project_file(root, &file) {
                    Ok(()) => ConfigReply::Done,
                    Err(e) => ConfigReply::Error {
                        message: format!(".zetty/project.json not written: {e}"),
                    },
                }
            }
            ConfigRequest::ApproveCommands {
                key,
                project_name,
                source,
                commands,
            } => ConfigReply::Approval {
                run: self.approve(&key, project_name, source, commands),
            },
            ConfigRequest::WindowAnswer {
                ask,
                answer: WindowAnswer::Trust { run },
            } => {
                if let Some(waiting) = self.lock_asks().remove(&ask) {
                    let _ = waiting.send(run);
                }
                ConfigReply::Done
            }
            pure_one => pure(pure_one),
        }
    }

    fn lock_files(&self) -> std::sync::MutexGuard<'_, ()> {
        self.files.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_asks(&self) -> std::sync::MutexGuard<'_, HashMap<u64, mpsc::Sender<bool>>> {
        self.asks.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn commit(&self, config: AppConfig, seq: u64) -> ConfigReply {
        match self.service.commit(&config, seq) {
            Ok(seq) => ConfigReply::Config {
                snapshot: snapshot(seq, config, &self.home),
            },
            Err(Commit::Stale) => ConfigReply::Stale,
            Err(Commit::Io(message)) => ConfigReply::Error {
                message: format!("the config file was not saved: {message}"),
            },
        }
    }

    /// Plans every value on the current file and saves them together; a
    /// plan made stale by an outside edit is planned again (nothing here
    /// was shown to anyone). Values that change nothing write nothing (a
    /// Settings field commits on Enter and again on focus loss).
    fn set_values(&self, values: &[(String, String)], context: &Context) -> ConfigReply {
        for _ in 0..3 {
            let (seq, current) = self.service.current();
            let mut next = current.clone();
            for (key, value) in values {
                let command = ConfigCommand {
                    key: Some(key.clone()),
                    value: Some(value.clone()),
                    ..ConfigCommand::new(Action::Set)
                };
                match app_editor::plan(&command, &next, context) {
                    Ok(planned) if planned.checks != Checks::default() => {
                        return ConfigReply::Refused {
                            message: format!(
                                "{key} needs the app's check: plan_config_edit, then commit_config"
                            ),
                        };
                    }
                    Ok(planned) => next = planned.config,
                    Err(e) => return refused(e),
                }
            }
            if next == current {
                return ConfigReply::Config {
                    snapshot: snapshot(seq, current, &self.home),
                };
            }
            match self.commit(next, seq) {
                ConfigReply::Stale => continue,
                reply => return reply,
            }
        }
        ConfigReply::Stale
    }

    fn resolve_layout(&self, root: &str) -> ConfigReply {
        let repo = load_project_file(Path::new(root)).and_then(|f| f.layout_template);
        let (template, source) = match repo {
            Some(t) => (t, LayoutSource::RepoFile),
            None => match self.layouts.load() {
                Some(t) => (t, LayoutSource::GlobalDefault),
                None => {
                    return ConfigReply::LayoutResolved {
                        resolved: None,
                        commands: vec![],
                        status: status_line(None),
                    };
                }
            },
        };
        resolved_layout(template, source, root)
    }

    /// A repo's startup commands run only once the person has seen exactly
    /// these and said yes; the user's own default never asks.
    fn approve(
        &self,
        key: &str,
        project_name: String,
        source: LayoutSource,
        commands: Vec<TemplateCommand>,
    ) -> bool {
        if commands.is_empty() || source == LayoutSource::GlobalDefault {
            return true;
        }
        if self.trust.load().allows(&commands, key) {
            return true;
        }
        let ask = self.next_ask.fetch_add(1, Ordering::Relaxed) + 1;
        let (answer, answered) = mpsc::channel();
        {
            let mut asks = self.lock_asks();
            // Checked under the lock `shutdown` drains, so no ask is left waiting.
            if self.closed.load(Ordering::SeqCst) {
                return false;
            }
            asks.insert(ask, answer);
        }
        let request = WindowRequest::TrustCommands {
            project_name,
            commands: commands.clone(),
        };
        if !self.window.ask(ask, &request) {
            self.lock_asks().remove(&ask);
            return false;
        }
        let run = answered.recv().unwrap_or(false);
        if run {
            let _files = self.lock_files();
            let mut trust = self.trust.load();
            trust.approve(&commands, key);
            // Not remembered means asked again next time; the run stands.
            let _ = self.trust.save(&trust);
        }
        run
    }

    /// Every ask still waiting is answered "do not run", and the watch is
    /// stopped. The core answers nothing new that needs the window after.
    pub fn shutdown(&self) {
        let waiting: Vec<_> = {
            let mut asks = self.lock_asks();
            self.closed.store(true, Ordering::SeqCst);
            asks.drain().map(|(_, answer)| answer).collect()
        };
        for answer in waiting {
            let _ = answer.send(false);
        }
        self.service.stop();
    }

    /// Runs `f` while holding every lock the service requests take, so a
    /// test can show the pure ones never wait on them.
    #[doc(hidden)]
    pub fn while_locked<R>(&self, f: impl FnOnce() -> R) -> R {
        let _files = self.lock_files();
        let _asks = self.lock_asks();
        self.service.while_locked(f)
    }
}

impl Drop for ConfigCore {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// `template`'s folders made absolute against `root` (a missing one opens
/// at the root), with its startup commands and the Layout row's words.
fn resolved_layout(template: LayoutTemplate, source: LayoutSource, root: &str) -> ConfigReply {
    let status = status_line(Some(&ResolvedLayout {
        template: template.clone(),
        source,
    }));
    let commands = startup_commands(&template);
    let resolved = resolve_dirs(&template, root, &|p| Path::new(p).is_dir())
        .map(|template| ResolvedLayout { template, source });
    ConfigReply::LayoutResolved {
        resolved,
        commands,
        status,
    }
}
