//! The Zetty app's persisted project (`workspace.json`'s `projects[]`, as
//! `Sources/ZettyCore/Model/Project.swift` and friends encode it), read
//! into the server's model and written back. Ids are kept: a surface's
//! UUID is its pane's id, so both sides name the same pane. Only what the
//! server holds is written; the app keeps its own view state (sort order,
//! Space, file tree, titles) when it takes a project back.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Id;
use crate::tree::{Dir, Elsewhere, Node, Owner, Pane};
use crate::workspace::{Project, Tab};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppProject {
    pub id: String,
    pub name: String,
    pub root_path: String,
    #[serde(default)]
    pub preserve_sessions: bool,
    #[serde(default)]
    pub is_hibernated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone_source: Option<String>,
    #[serde(default)]
    pub is_home: bool,
    #[serde(default)]
    pub kept_awake: bool,
    /// Seconds since 2001 (Foundation's `Date` as `JSONEncoder` writes it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<f64>,
    #[serde(default)]
    pub sessions: Vec<AppSession>,
    /// The project's `auto-hibernate` override. The app keeps it in the
    /// project's settings file and adds it to the copy it sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_hibernate: Option<bool>,
    /// The project's environment, also from its settings file, added to
    /// the copy the app sends as `autoHibernate` is. Never exported back.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

/// Foundation's reference date, in seconds since 1970.
const APPLE_EPOCH: f64 = 978_307_200.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSession {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub tabs: Vec<AppTab>,
    #[serde(default)]
    pub active_tab_index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppTab {
    pub id: String,
    pub title: String,
    pub layout: AppLayout,
    #[serde(
        rename = "focusedSurfaceID",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub focused_surface_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppLayout {
    pub root: AppNode,
}

/// Swift's synthesized coding of `SurfaceNode`: `{"leaf":{"_0":…}}` and
/// `{"split":{"direction":…,"ratio":…,"first":…,"second":…}}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppNode {
    Leaf {
        #[serde(rename = "_0")]
        surface: AppSurface,
    },
    Split {
        direction: AppDirection,
        ratio: f64,
        first: Box<AppNode>,
        second: Box<AppNode>,
    },
}

/// The app names a split by its divider: `vertical` lays the panes side by
/// side, `horizontal` stacks them (`Layout.swift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppDirection {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSurface {
    pub id: String,
    pub working_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_directory: Option<String>,
    #[serde(rename = "accountID", default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default)]
    pub file_tree_visible: bool,
}

/// The app's sentinel for "the default login" (`AgentAccountSupport`).
const DEFAULT_ACCOUNT: &str = "@default";

/// A surface's (or any) id, as the app writes it or as 32 hex digits.
pub fn id_of(s: &str) -> Result<Id, String> {
    parse_uuid(s, "pane")
}

/// The app's zmx session for a surface: `zetty-` and the first 8 hex
/// digits of its id (`SessionPersistence.sessionName`).
pub fn zmx_session(id: Id) -> String {
    format!("zetty-{}", &id.to_string()[..8])
}

/// Every surface id in `app`, in order.
pub fn surfaces(app: &AppProject) -> Vec<String> {
    fn walk(n: &AppNode, out: &mut Vec<String>) {
        match n {
            AppNode::Leaf { surface } => out.push(surface.id.clone()),
            AppNode::Split { first, second, .. } => {
                walk(first, out);
                walk(second, out);
            }
        }
    }
    let mut out = Vec::new();
    for t in app.sessions.iter().flat_map(|s| &s.tabs) {
        walk(&t.layout.root, &mut out);
    }
    out
}

fn parse_uuid(s: &str, what: &str) -> Result<Id, String> {
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    Id::parse(&hex.to_ascii_lowercase()).ok_or_else(|| format!("not a {what} id: {s:?}"))
}

/// A UUID as Swift's `JSONEncoder` writes it: upper case, hyphenated.
fn uuid(id: Id) -> String {
    let h = id.to_string().to_ascii_uppercase();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// The app's project as the server's. `elsewhere` marks the panes that
/// still live in zmx or the app; `client` owns the panes of a project that
/// does not preserve its sessions (they end with that client), the server
/// those of one that does.
pub fn import(
    app: &AppProject,
    elsewhere: &BTreeMap<Id, Elsewhere>,
    client: Option<&str>,
) -> Result<Project, String> {
    let owner = match (app.preserve_sessions, client) {
        (false, Some(token)) => Owner::Client(token.to_owned()),
        _ => Owner::Server,
    };
    let mut tabs = Vec::new();
    for session in &app.sessions {
        for tab in &session.tabs {
            tabs.push(Tab {
                id: parse_uuid(&tab.id, "tab")?,
                title: tab.title.clone(),
                root: node(&tab.layout.root, elsewhere, &owner)?,
            });
        }
    }
    Ok(Project {
        id: parse_uuid(&app.id, "project")?,
        name: app.name.clone(),
        root: app.root_path.clone(),
        hibernated: app.is_hibernated,
        preserve: app.preserve_sessions,
        tabs,
        clone_source: app.clone_source.clone(),
        home: app.is_home,
        kept_awake: app.kept_awake,
        last_used_at: app.last_used_at.map(|t| t + APPLE_EPOCH),
        auto_hibernate: app.auto_hibernate,
        scratch: false,
        env: app.env.clone(),
    })
}

fn node(n: &AppNode, elsewhere: &BTreeMap<Id, Elsewhere>, owner: &Owner) -> Result<Node, String> {
    Ok(match n {
        AppNode::Leaf { surface } => {
            let mut pane = Pane::new(
                surface
                    .current_directory
                    .clone()
                    .unwrap_or_else(|| surface.working_dir.clone()),
                owner.clone(),
            );
            pane.id = parse_uuid(&surface.id, "pane")?;
            pane.session = format!("p-{}", &pane.id.to_string()[..12]);
            pane.account = surface
                .account_id
                .clone()
                .filter(|a| a != DEFAULT_ACCOUNT && !a.is_empty());
            pane.elsewhere = elsewhere.get(&pane.id).cloned();
            if surface.current_directory.is_some() {
                pane.app_working_dir = Some(surface.working_dir.clone());
            }
            Node::Pane(pane)
        }
        AppNode::Split {
            direction,
            ratio,
            first,
            second,
        } => Node::Split {
            dir: match direction {
                AppDirection::Vertical => Dir::Horizontal,
                AppDirection::Horizontal => Dir::Vertical,
            },
            ratio: *ratio,
            first: Box::new(node(first, elsewhere, owner)?),
            second: Box::new(node(second, elsewhere, owner)?),
        },
    })
}

/// The server's project in the app's format: one session holding every
/// tab.
pub fn export(project: &Project) -> AppProject {
    AppProject {
        id: uuid(project.id),
        name: project.name.clone(),
        root_path: project.root.clone(),
        preserve_sessions: project.preserve,
        is_hibernated: project.hibernated,
        clone_source: project.clone_source.clone(),
        is_home: project.home,
        kept_awake: project.kept_awake,
        last_used_at: project.last_used_at.map(|t| t - APPLE_EPOCH),
        auto_hibernate: project.auto_hibernate,
        // The app is its source; its values never leave the server.
        env: BTreeMap::new(),
        sessions: vec![AppSession {
            id: uuid(project.id),
            title: project.name.clone(),
            tabs: project
                .tabs
                .iter()
                .map(|t| AppTab {
                    id: uuid(t.id),
                    title: t.title.clone(),
                    layout: AppLayout {
                        root: app_node(&t.root),
                    },
                    focused_surface_id: None,
                })
                .collect(),
            active_tab_index: 0,
        }],
    }
}

fn app_node(n: &Node) -> AppNode {
    match n {
        Node::Pane(p) => AppNode::Leaf {
            surface: AppSurface {
                id: uuid(p.id),
                // Where the app started it and where it is now, when the
                // app said both; else the one folder the server has.
                working_dir: p.app_working_dir.clone().unwrap_or_else(|| p.cwd.clone()),
                current_directory: p.app_working_dir.as_ref().map(|_| p.cwd.clone()),
                // The app stamps every pane it makes with a concrete
                // value: the default login is `@default`.
                account_id: Some(
                    p.account
                        .clone()
                        .unwrap_or_else(|| DEFAULT_ACCOUNT.to_owned()),
                ),
                file_tree_visible: false,
            },
        },
        Node::Split {
            dir,
            ratio,
            first,
            second,
        } => AppNode::Split {
            direction: match dir {
                Dir::Horizontal => AppDirection::Vertical,
                Dir::Vertical => AppDirection::Horizontal,
            },
            ratio: *ratio,
            first: Box::new(app_node(first)),
            second: Box::new(app_node(second)),
        },
    }
}
