//! `config` with no Zetty app: the user's config file
//! (`~/.config/zetty/config`, or where `ZETTY_CONFIG_FILE` or
//! `XDG_CONFIG_HOME` puts it) edited through the app's own editors in
//! zetty-config, so a key reads, sets and prints as the app's `zetty
//! config` would. `--project` edits the app's settings file for a project
//! zettyd knows. A key only the app can check (a Ghostty line, a binding,
//! a color scheme) is refused, naming the app.

use std::path::Path;

use zetty_config::app_editor::{self, Checks};
use zetty_config::descriptors::{Context, check};
use zetty_config::files::{
    ConfigFile, LayoutTemplateStore, Paths, ProjectSettingsStore, canonical_key, load_project_file,
};
use zetty_config::layout::{LayoutSource, ResolvedLayout, status_line};
use zetty_config::project::HOME_KEY;
use zetty_config::project_editor::{self, ProjectConfigState};
use zetty_config::report::{Action, ConfigCommand, ConfigReport, ProjectRef, parse_args, render};
use zetty_config::value::SettingRefusal;
use zetty_model::{Project, Workspace};

use crate::client::{CliError, EXIT_ERROR, EXIT_USAGE};
use crate::handoff::ServerView;
use crate::output::printable_text;

fn refused(refusal: SettingRefusal) -> CliError {
    CliError::new(EXIT_ERROR, refusal.0)
}

/// What only the app knows is absent: the keys that need it are refused.
fn context() -> Context {
    Context {
        app: false,
        ..Context::default()
    }
}

/// Runs `config` with `args` (after the verb) against the files at
/// `paths`, a project found in `server`'s workspace.
pub fn run(
    args: &[String],
    paths: &Paths,
    server: Option<&ServerView>,
) -> Result<String, CliError> {
    let (command, json) = parse_args(args).map_err(|u| CliError::new(EXIT_USAGE, u.0))?;
    let report = match &command.project {
        Some(name) => {
            let view = server.ok_or_else(|| {
                CliError::new(
                    EXIT_ERROR,
                    "--project needs the Zetty app or its server, which knows the project",
                )
            })?;
            let project = find(&view.workspace, name).map_err(refused)?;
            project_config(&command, project, paths)?
        }
        None => app_config(&command, paths)?,
    };
    // Values and names come from files and other people's projects: never
    // let one write to the terminal. JSON escapes them itself.
    Ok(match &report.message {
        Some(message) if !json => format!("{}\n", printable_text(message)),
        _ if !json => format!(
            "{}\n",
            printable_text(&render(&report, false, command.action))
        ),
        _ => format!("{}\n", render(&report, true, command.action)),
    })
}

fn app_config(command: &ConfigCommand, paths: &Paths) -> Result<ConfigReport, CliError> {
    let file = ConfigFile {
        path: paths.config_file.clone(),
    };
    match command.action {
        Action::List => app_editor::report(&file.load().0, command.all, None).map_err(refused),
        Action::Get => {
            app_editor::report(&file.load().0, false, command.key.as_deref()).map_err(refused)
        }
        Action::Set | Action::Unset => {
            let (current, _) = file.load_or_seed();
            let planned = app_editor::plan(command, &current, &context()).map_err(refused)?;
            // Ghostty lines and key bindings are checked by the app.
            if planned.checks != Checks::default() {
                return Err(refused(check::needs_app(
                    command.key.as_deref().unwrap_or(""),
                )));
            }
            if planned.config != current {
                file.save(&planned.config).map_err(|e| {
                    CliError::new(
                        EXIT_ERROR,
                        format!("could not save {}: {e}", file.path.display()),
                    )
                })?;
            }
            Ok(ConfigReport {
                scope: "app".into(),
                project: None,
                settings: vec![],
                message: Some(planned.message),
            })
        }
    }
}

fn project_config(
    command: &ConfigCommand,
    project: &Project,
    paths: &Paths,
) -> Result<ConfigReport, CliError> {
    let key = if project.home {
        HOME_KEY.to_owned()
    } else {
        canonical_key(&project.root, &paths.home)
    };
    let store = ProjectSettingsStore {
        dir: paths.app_support.clone(),
    };
    let mut file = store.load();
    let state = ProjectConfigState {
        project_name: project.name.clone(),
        settings: file.get(&key).cloned().unwrap_or_default(),
        layout: layout_status(project, paths),
        // Moving a project between the server and the app is the app's.
        server_panes: None,
        server_project: None,
        global: ConfigFile {
            path: paths.config_file.clone(),
        }
        .load()
        .0,
        server_switching: false,
    };
    let id = project.id.to_string();
    let reference = ProjectRef {
        id: id.get(..8).unwrap_or(&id).to_owned(),
        name: project.name.clone(),
    };
    match command.action {
        Action::List => {
            project_editor::report(&state, &reference, command.all, None, &[]).map_err(refused)
        }
        Action::Get => {
            project_editor::report(&state, &reference, false, command.key.as_deref(), &[])
                .map_err(refused)
        }
        Action::Set | Action::Unset => {
            let (settings, action, message) =
                project_editor::apply(command, &state, &context()).map_err(refused)?;
            if action.is_some() {
                return Err(refused(check::needs_app(
                    command.key.as_deref().unwrap_or(""),
                )));
            }
            if settings != state.settings {
                file.set(&key, settings);
                store.save(&file).map_err(|e| {
                    CliError::new(
                        EXIT_ERROR,
                        format!("could not save {}'s settings: {e}", project.name),
                    )
                })?;
            }
            Ok(ConfigReport {
                scope: "project".into(),
                project: Some(reference),
                settings: vec![],
                message: Some(message),
            })
        }
    }
}

/// The Layout row's words, as the app shows them: the repo file's
/// template, else the default the user captured.
fn layout_status(project: &Project, paths: &Paths) -> String {
    let resolved = load_project_file(Path::new(&project.root))
        .and_then(|f| f.layout_template)
        .map(|template| ResolvedLayout {
            template,
            source: LayoutSource::RepoFile,
        })
        .or_else(|| {
            LayoutTemplateStore {
                dir: paths.app_support.clone(),
            }
            .load()
            .map(|template| ResolvedLayout {
                template,
                source: LayoutSource::GlobalDefault,
            })
        });
    status_line(resolved.as_ref())
}

/// The project `query` names, as the app's `zetty config` finds it: the
/// one of that name (any case); two or more are an error listing their
/// ids; else the one whose id starts with it (4 characters or more).
fn find<'a>(ws: &'a Workspace, query: &str) -> Result<&'a Project, SettingRefusal> {
    let wanted = query.trim();
    let named: Vec<&Project> = ws
        .projects
        .iter()
        .filter(|p| p.name.to_lowercase() == wanted.to_lowercase())
        .collect();
    match named.as_slice() {
        [one] => return Ok(one),
        [] => {}
        many => {
            let listed = many
                .iter()
                .map(|p| format!("{} ({})", p.name, p.id.to_string().get(..8).unwrap_or("")))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(SettingRefusal(format!(
                "{} projects named \"{wanted}\": {listed} — use the id",
                many.len()
            )));
        }
    }
    let prefix = wanted.to_lowercase().replace('-', "");
    if prefix.chars().count() >= 4 {
        let by_id: Vec<&Project> = ws
            .projects
            .iter()
            .filter(|p| p.id.to_string().starts_with(&prefix))
            .collect();
        if let [one] = by_id.as_slice() {
            return Ok(one);
        }
    }
    Err(SettingRefusal(format!("no project named \"{wanted}\"")))
}
