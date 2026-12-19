//! `import-project` and `export-project`: a project switched over from the
//! app, and back, in the app's format.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use zetty_model::app_format::{self, AppProject};
use zetty_proto::Msg;

use crate::client::{self, CliError, EXIT_ERROR, request, unexpected};
use crate::{drive, layout};

pub fn import(file: &Path, zmx: Option<&str>) -> Result<String, CliError> {
    let text = std::fs::read_to_string(file)
        .map_err(|e| CliError::new(EXIT_ERROR, format!("cannot read {}: {e}", file.display())))?;
    let project: Value = serde_json::from_str(&text)
        .map_err(|e| CliError::new(EXIT_ERROR, format!("{} is not JSON: {e}", file.display())))?;
    let app: AppProject = serde_json::from_value(project.clone()).map_err(|e| {
        CliError::new(
            EXIT_ERROR,
            format!("{} is not an app project: {e}", file.display()),
        )
    })?;
    let surfaces = app_format::surfaces(&app);
    let mut elsewhere = BTreeMap::new();
    if let Some(binary) = zmx {
        for s in &surfaces {
            let id = app_format::id_of(s).map_err(|e| CliError::new(EXIT_ERROR, e))?;
            elsewhere.insert(
                s.clone(),
                json!({"kind": "zmx", "session": app_format::zmx_session(id), "binary": binary}),
            );
        }
    }
    let mut sup = client::supervisor()?;
    let msg = Msg::ImportProject {
        project,
        elsewhere: json!(elsewhere),
        client: None,
    };
    match request(&mut sup, msg)? {
        Msg::Edited { .. } => {
            let tabs: usize = app.sessions.iter().map(|s| s.tabs.len()).sum();
            Ok(format!(
                "imported {}: {} panes, {tabs} tabs\n",
                crate::output::printable(&app.name),
                surfaces.len()
            ))
        }
        other => Err(unexpected(&other)),
    }
}

pub fn export(name: &str, release: bool) -> Result<String, CliError> {
    let mut sup = client::supervisor()?;
    let ws = drive::workspace(&mut sup)?;
    let id = layout::project(&ws, Some(name))?.id.to_string();
    match request(
        &mut sup,
        Msg::ExportProject {
            project: id,
            release,
        },
    )? {
        Msg::Exported { project } => Ok(format!(
            "{}\n",
            serde_json::to_string_pretty(&project).unwrap_or_default()
        )),
        other => Err(unexpected(&other)),
    }
}
