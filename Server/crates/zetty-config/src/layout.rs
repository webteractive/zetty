//! Layout templates (`LayoutTemplate`): a saved tab and split arrangement
//! whose panes keep their folder relative to the project root ("." is the
//! root; a folder outside it stays absolute) and an optional startup
//! command. One per project in `.zetty/project.json`, or one default.

use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

fn one() -> i64 {
    1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutTemplate {
    #[serde(default = "one")]
    pub schema_version: i64,
    #[serde(default)]
    pub tabs: Vec<TemplateTab>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TemplateTab {
    pub root: TemplateNode,
}

/// A pane or a split, coded with a `type` of "pane" or "split" so a file
/// written by hand stays readable.
#[derive(Clone, Debug, PartialEq)]
pub enum TemplateNode {
    Pane {
        working_dir: String,
        command: Option<String>,
    },
    /// `direction` is a split direction's word: "horizontal" or "vertical".
    Split {
        direction: String,
        ratio: f64,
        first: Box<TemplateNode>,
        second: Box<TemplateNode>,
    },
}

const DIRECTIONS: [&str; 2] = ["horizontal", "vertical"];

impl Serialize for TemplateNode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        match self {
            TemplateNode::Pane {
                working_dir,
                command,
            } => {
                map.serialize_entry("type", "pane")?;
                map.serialize_entry("workingDir", working_dir)?;
                if let Some(command) = command {
                    map.serialize_entry("command", command)?;
                }
            }
            TemplateNode::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                map.serialize_entry("type", "split")?;
                map.serialize_entry("direction", direction)?;
                map.serialize_entry("ratio", ratio)?;
                map.serialize_entry("first", first)?;
                map.serialize_entry("second", second)?;
            }
        }
        map.end()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawNode {
    #[serde(rename = "type")]
    kind: String,
    working_dir: Option<String>,
    command: Option<String>,
    direction: Option<String>,
    ratio: Option<f64>,
    first: Option<Box<TemplateNode>>,
    second: Option<Box<TemplateNode>>,
}

impl<'de> Deserialize<'de> for TemplateNode {
    /// As the app reads one: a pane's folder defaults to the root and a
    /// split's ratio to half; anything else missing, or a type or direction
    /// it does not know, is an error.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawNode::deserialize(deserializer)?;
        match raw.kind.as_str() {
            "pane" => Ok(TemplateNode::Pane {
                working_dir: raw.working_dir.unwrap_or_else(|| ".".into()),
                command: raw.command,
            }),
            "split" => {
                let direction = raw
                    .direction
                    .ok_or_else(|| D::Error::missing_field("direction"))?;
                if !DIRECTIONS.contains(&direction.as_str()) {
                    return Err(D::Error::unknown_variant(&direction, &DIRECTIONS));
                }
                Ok(TemplateNode::Split {
                    direction,
                    ratio: raw.ratio.unwrap_or(0.5),
                    first: raw.first.ok_or_else(|| D::Error::missing_field("first"))?,
                    second: raw
                        .second
                        .ok_or_else(|| D::Error::missing_field("second"))?,
                })
            }
            other => Err(D::Error::custom(format!("unknown node type \"{other}\""))),
        }
    }
}

impl TemplateNode {
    fn map_dirs(&self, f: &dyn Fn(&str) -> String) -> TemplateNode {
        match self {
            TemplateNode::Pane {
                working_dir,
                command,
            } => TemplateNode::Pane {
                working_dir: f(working_dir),
                command: command.clone(),
            },
            TemplateNode::Split {
                direction,
                ratio,
                first,
                second,
            } => TemplateNode::Split {
                direction: direction.clone(),
                ratio: *ratio,
                first: Box::new(first.map_dirs(f)),
                second: Box::new(second.map_dirs(f)),
            },
        }
    }

    fn commands(&self, out: &mut Vec<TemplateCommand>) {
        match self {
            TemplateNode::Pane {
                working_dir,
                command: Some(command),
            } if !command.is_empty() => out.push(TemplateCommand {
                working_dir: working_dir.clone(),
                command: command.clone(),
            }),
            TemplateNode::Pane { .. } => {}
            TemplateNode::Split { first, second, .. } => {
                first.commands(out);
                second.commands(out);
            }
        }
    }
}

impl LayoutTemplate {
    fn map_dirs(&self, f: &dyn Fn(&str) -> String) -> LayoutTemplate {
        let tabs = self
            .tabs
            .iter()
            .map(|t| TemplateTab {
                root: t.root.map_dirs(f),
            })
            .collect();
        LayoutTemplate {
            schema_version: self.schema_version,
            tabs,
        }
    }
}

/// A live arrangement (absolute folders) as a template: folders inside
/// `root` become relative, "." for the root itself; the rest stay absolute.
pub fn capture(absolute: &LayoutTemplate, root: &str) -> LayoutTemplate {
    let prefix = if root.ends_with('/') {
        root.to_owned()
    } else {
        format!("{root}/")
    };
    absolute.map_dirs(&|path| {
        if path == root {
            ".".into()
        } else {
            path.strip_prefix(&prefix).unwrap_or(path).to_owned()
        }
    })
}

/// The template's folders made absolute against `root`. A folder that is
/// not there falls back to the root, so a stale template still opens. None
/// for a template with no tabs.
pub fn resolve_dirs(
    template: &LayoutTemplate,
    root: &str,
    is_dir: &dyn Fn(&str) -> bool,
) -> Option<LayoutTemplate> {
    if template.tabs.is_empty() {
        return None;
    }
    Some(template.map_dirs(&|dir| {
        let candidate = if dir == "." || dir.is_empty() {
            root.to_owned()
        } else if dir.starts_with('/') {
            dir.to_owned()
        } else {
            join(root, dir)
        };
        if is_dir(&candidate) {
            candidate
        } else {
            root.to_owned()
        }
    }))
}

/// `NSString.appendingPathComponent` for the cases a template holds.
fn join(root: &str, component: &str) -> String {
    let base = root.trim_end_matches('/');
    let component = component.trim_end_matches('/');
    format!("{base}/{component}")
}

/// One pane's startup command, with the folder as the template wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateCommand {
    pub working_dir: String,
    pub command: String,
}

/// Every pane's startup command, tab by tab, first pane first.
pub fn startup_commands(template: &LayoutTemplate) -> Vec<TemplateCommand> {
    let mut out = Vec::new();
    for tab in &template.tabs {
        tab.root.commands(&mut out);
    }
    out
}

/// Where a project's template came from: the repo's own file (written by
/// whoever wrote the repo) or the user's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutSource {
    RepoFile,
    GlobalDefault,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResolvedLayout {
    pub template: LayoutTemplate,
    pub source: LayoutSource,
}

/// The Project Settings sheet's Layout row.
pub fn status_line(resolved: Option<&ResolvedLayout>) -> String {
    let Some(resolved) = resolved else {
        return "None".into();
    };
    let source = match resolved.source {
        LayoutSource::RepoFile => "Repo file",
        LayoutSource::GlobalDefault => "Global default",
    };
    let count = resolved.template.tabs.len();
    format!(
        "{source} — {count} tab{}",
        if count == 1 { "" } else { "s" }
    )
}
