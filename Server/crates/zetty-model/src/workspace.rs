//! Projects, tabs, and the edits that change them.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::agents::AgentInfo;
use crate::id::Id;
use crate::tree::{Dir, Node, Owner, Pane, RATIO_MAX, RATIO_MIN};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub id: Id,
    #[serde(default)]
    pub title: String,
    pub root: Node,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: Id,
    pub name: String,
    pub root: String,
    #[serde(default)]
    pub hibernated: bool,
    /// Keep sessions when the app quits (the app's preserve-sessions).
    #[serde(default = "yes")]
    pub preserve: bool,
    #[serde(default)]
    pub tabs: Vec<Tab>,
    /// For a clone, the root of the project it was copied from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone_source: Option<String>,
    /// The app's Home project: never hibernated.
    #[serde(default, skip_serializing_if = "is_false")]
    pub home: bool,
    /// Left awake by a hibernate that failed: auto-hibernate passes it over
    /// until it is used again.
    #[serde(default, skip_serializing_if = "is_false")]
    pub kept_awake: bool,
    /// When it was last used, seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<f64>,
    /// The project's own auto-hibernate setting; none follows the global one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_hibernate: Option<bool>,
    /// A throwaway terminal's project (`zetty scratch`): gone with its last
    /// pane, never rebuilt after a reboot.
    #[serde(default, skip_serializing_if = "is_false")]
    pub scratch: bool,
    /// The project's own environment (the app's Project Settings →
    /// Environment), given to every pane the server starts in it, before
    /// the pane's account's (which wins a clash, as in the app).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

fn is_false(b: &bool) -> bool {
    !b
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub version: u32,
    /// Bumped by every successful edit, so clients apply changes in order.
    pub seq: u64,
    pub projects: Vec<Project>,
}

impl Default for Workspace {
    fn default() -> Workspace {
        Workspace {
            version: 1,
            seq: 0,
            projects: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Edit {
    NewProject {
        name: String,
        root: String,
        preserve: bool,
        /// Set for a clone: the root of its source.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clone_source: Option<String>,
    },
    RemoveProject {
        project: Id,
    },
    RenameProject {
        project: Id,
        name: String,
    },
    NewTab {
        project: Id,
        cwd: String,
        owner: Owner,
        /// The account its sessions run under (a split inherits it).
        #[serde(default)]
        account: Option<String>,
    },
    CloseTab {
        tab: Id,
    },
    RenameTab {
        tab: Id,
        title: String,
    },
    Split {
        pane: Id,
        dir: Dir,
        cwd: String,
        /// The new pane's account; none inherits the split pane's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    ClosePane {
        pane: Id,
    },
    /// Moves `pane` out of its split into a tab of its own, right after its
    /// tab; its session goes on. A tab's only pane is `Invalid`.
    BreakPane {
        pane: Id,
    },
    /// The ratio of the split directly holding `pane`.
    SetRatio {
        pane: Id,
        ratio: f64,
    },
    SetCwd {
        pane: Id,
        cwd: String,
    },
    SetHibernated {
        project: Id,
        hibernated: bool,
    },
    /// Marks a project left awake by a failed hibernate (or clears it).
    SetKeptAwake {
        project: Id,
        kept_awake: bool,
    },
    /// A scratch project named `name`, rooted at `root`, with one pane
    /// there owned by `owner`.
    NewScratch {
        name: String,
        root: String,
        owner: Owner,
    },
    /// The account a pane's sessions run under, from its next start.
    SetAccount {
        pane: Id,
        account: Option<String>,
    },
    /// Keeps (or with none, forgets) the agent a pane runs.
    SetAgent {
        pane: Id,
        agent: Option<AgentInfo>,
    },
    /// A project taken from the app, its ids kept. Sessions start for the
    /// panes of an awake project that do not live elsewhere; an id the
    /// workspace has already is `Exists`.
    ImportProject {
        project: Project,
    },
    /// A switched project's new layout from the app, which keeps editing
    /// it: replaces the project of the same id in place, keeping each
    /// pane's agent. No session starts, and only a server pane the app now
    /// marks elsewhere ends (the app opens and closes its panes itself); an
    /// id another project holds is `Exists`, a project the workspace lacks
    /// `NotFound`.
    ReplaceProject {
        project: Project,
    },
    /// A pane that lived in zmx or the app is the server's now: its
    /// session starts here.
    MoveToServer {
        pane: Id,
    },
    /// Takes a project out of the tree for the app to take back. Its
    /// sessions go on; `Applied::released` holds it as it was.
    ReleaseProject {
        project: Id,
    },
}

/// What an edit did to sessions: which panes need a session started, and
/// which had theirs end.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<Id>,
    pub created: Vec<Pane>,
    pub removed: Vec<Pane>,
    /// The project `ReleaseProject` took out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released: Option<Box<Project>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EditError {
    NotFound(Id),
    /// The pane is a tab's only pane: there is no split to size.
    NoSplit(Id),
    /// An imported id the workspace already has.
    Exists(Id),
    Invalid(String),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::NotFound(id) => write!(f, "nothing with id {id}"),
            EditError::NoSplit(id) => write!(f, "pane {id} is not in a split"),
            EditError::Exists(id) => write!(f, "the workspace has {id} already"),
            EditError::Invalid(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for EditError {}

/// The most panes a project brought in whole may have: an import starts
/// each one's session under the edit lock, one after another, and no
/// window holds this many.
pub const MAX_PANES_PER_PROJECT: usize = 128;

/// How many splits a tab nests, one inside another. Each costs two levels of
/// the saved workspace's JSON, which serde_json reads back only to 128: past
/// about 60 the next start finds `workspace.json` unreadable and sets the
/// whole workspace aside. No window shows panes this small anyway.
pub const MAX_SPLIT_DEPTH: usize = 32;

/// A project brought in whole (`ImportProject`, `ReplaceProject`): at
/// most `MAX_PANES_PER_PROJECT` panes, and checked as a saved workspace is: a ratio that is not a number saves as null, and
/// a file that does not load sets the whole workspace aside; a pane with
/// another's session name would share its holder. And no agent: the server
/// records that from a pane's hooks, never from a client (a raw edit could
/// otherwise set what a reboot resumes).
fn incoming(project: &mut Project) -> Result<(), EditError> {
    let panes: usize = project.tabs.iter().map(|t| t.root.panes().len()).sum();
    if panes > MAX_PANES_PER_PROJECT {
        return Err(EditError::Invalid(format!(
            "a project of {panes} panes is more than {MAX_PANES_PER_PROJECT}"
        )));
    }
    for t in &mut project.tabs {
        if t.root.depth() > MAX_SPLIT_DEPTH {
            return Err(EditError::Invalid(format!(
                "a tab nests splits {} deep, more than {MAX_SPLIT_DEPTH}",
                t.root.depth()
            )));
        }
        t.root.fit_ratios().map_err(EditError::Invalid)?;
        for pane in t.root.panes() {
            if pane.session != format!("p-{}", &pane.id.to_string()[..12]) {
                return Err(EditError::Invalid(format!(
                    "pane {} has the session {:?}, not its own",
                    pane.id, pane.session
                )));
            }
            if pane.agent.is_some() {
                return Err(EditError::Invalid(format!(
                    "pane {} brings an agent: the server records that from its hooks",
                    pane.id
                )));
            }
        }
    }
    Ok(())
}

impl Workspace {
    pub fn project(&self, id: Id) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    /// A scratch project is its pane: it goes with the last one.
    fn drop_if_empty_scratch(&mut self, pi: usize) {
        if self.projects[pi].scratch && self.projects[pi].tabs.is_empty() {
            self.projects.remove(pi);
        }
    }

    fn project_mut(&mut self, id: Id) -> Result<&mut Project, EditError> {
        self.projects
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or(EditError::NotFound(id))
    }

    pub fn tab(&self, id: Id) -> Option<&Tab> {
        self.projects
            .iter()
            .flat_map(|p| &p.tabs)
            .find(|t| t.id == id)
    }

    /// Every pane, with its project and tab.
    pub fn panes(&self) -> impl Iterator<Item = (&Project, &Tab, &Pane)> {
        self.projects.iter().flat_map(|p| {
            p.tabs
                .iter()
                .flat_map(move |t| t.root.panes().into_iter().map(move |pane| (p, t, pane)))
        })
    }

    pub fn find_pane(&self, id: Id) -> Option<(&Project, &Tab, &Pane)> {
        self.panes().find(|(_, _, p)| p.id == id)
    }

    /// (project index, tab index) of the tab holding pane `id`.
    fn locate(&self, id: Id) -> Result<(usize, usize), EditError> {
        for (pi, p) in self.projects.iter().enumerate() {
            for (ti, t) in p.tabs.iter().enumerate() {
                if t.root.find(id).is_some() {
                    return Ok((pi, ti));
                }
            }
        }
        Err(EditError::NotFound(id))
    }

    fn locate_tab(&self, id: Id) -> Result<(usize, usize), EditError> {
        for (pi, p) in self.projects.iter().enumerate() {
            if let Some(ti) = p.tabs.iter().position(|t| t.id == id) {
                return Ok((pi, ti));
            }
        }
        Err(EditError::NotFound(id))
    }

    /// After a reboot: zmx and the app lost their sessions, so every pane
    /// of an awake project that lived there is the server's now. The
    /// panes it changed (recovery starts their sessions).
    pub fn bring_home(&mut self) -> Vec<Id> {
        let mut moved = Vec::new();
        for p in self.projects.iter_mut().filter(|p| !p.hibernated) {
            for t in &mut p.tabs {
                for pane in t.root.panes_mut() {
                    if pane.elsewhere.take().is_some() {
                        moved.push(pane.id);
                    }
                }
            }
        }
        if !moved.is_empty() {
            self.seq += 1;
        }
        moved
    }

    /// An id `project` brings that the workspace has already, or that it
    /// brings twice itself: two panes with one id would share one holder.
    fn clash(&self, project: &Project) -> Option<Id> {
        let mut ids = vec![project.id];
        let mut sessions = Vec::new();
        for t in &project.tabs {
            if ids.contains(&t.id) {
                return Some(t.id);
            }
            ids.push(t.id);
            for pane in t.root.panes() {
                if ids.contains(&pane.id) || sessions.contains(&&pane.session) {
                    return Some(pane.id);
                }
                ids.push(pane.id);
                sessions.push(&pane.session);
            }
        }
        for p in &self.projects {
            if ids.contains(&p.id) {
                return Some(p.id);
            }
            for t in &p.tabs {
                if ids.contains(&t.id) {
                    return Some(t.id);
                }
                for pane in t.root.panes() {
                    if ids.contains(&pane.id) || sessions.contains(&&pane.session) {
                        return Some(pane.id);
                    }
                }
            }
        }
        None
    }

    /// Checks a workspace read from disk: every pane's session is the one
    /// its id names (the server starts, probes and ends that session, so a
    /// name edited in could reach any), and no id is used twice. Split
    /// ratios are brought into range; one that is not a number is an error.
    pub fn validate(&mut self) -> Result<(), String> {
        let mut ids = std::collections::HashSet::new();
        for project in &mut self.projects {
            if !ids.insert(project.id) {
                return Err(format!("project {} appears twice", project.id));
            }
            for tab in &mut project.tabs {
                if !ids.insert(tab.id) {
                    return Err(format!("tab {} appears twice", tab.id));
                }
                tab.root.fit_ratios()?;
                for pane in tab.root.panes() {
                    if !ids.insert(pane.id) {
                        return Err(format!("pane {} appears twice", pane.id));
                    }
                    if pane.session != format!("p-{}", &pane.id.to_string()[..12]) {
                        return Err(format!(
                            "pane {} has the session {:?}, not its own",
                            pane.id, pane.session
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// Applies one edit. On error nothing changed and `seq` stays.
    pub fn apply(&mut self, edit: Edit) -> Result<Applied, EditError> {
        let applied = self.apply_inner(edit)?;
        self.seq += 1;
        Ok(applied)
    }

    fn apply_inner(&mut self, edit: Edit) -> Result<Applied, EditError> {
        let mut out = Applied::default();
        match edit {
            Edit::NewProject {
                name,
                root,
                preserve,
                clone_source,
            } => {
                let id = Id::random();
                self.projects.push(Project {
                    id,
                    name,
                    root,
                    hibernated: false,
                    preserve,
                    tabs: Vec::new(),
                    clone_source,
                    home: false,
                    kept_awake: false,
                    last_used_at: None,
                    auto_hibernate: None,
                    scratch: false,
                    env: BTreeMap::new(),
                });
                out.project = Some(id);
            }
            Edit::RemoveProject { project } => {
                let i = self
                    .projects
                    .iter()
                    .position(|p| p.id == project)
                    .ok_or(EditError::NotFound(project))?;
                let p = self.projects.remove(i);
                if !p.hibernated {
                    out.removed = p
                        .tabs
                        .iter()
                        .flat_map(|t| t.root.panes())
                        .cloned()
                        .collect();
                }
            }
            Edit::RenameProject { project, name } => self.project_mut(project)?.name = name,
            Edit::NewTab {
                project,
                cwd,
                owner,
                account,
            } => {
                let p = self.project_mut(project)?;
                let mut pane = Pane::new(cwd, owner);
                pane.account = account;
                p.tabs.push(Tab {
                    id: Id::random(),
                    title: String::new(),
                    root: Node::Pane(pane.clone()),
                });
                if !p.hibernated {
                    out.created.push(pane);
                }
                out.project = Some(project);
            }
            Edit::CloseTab { tab } => {
                let (pi, ti) = self.locate_tab(tab)?;
                let p = &mut self.projects[pi];
                let t = p.tabs.remove(ti);
                if !p.hibernated {
                    out.removed = t.root.panes().into_iter().cloned().collect();
                }
                self.drop_if_empty_scratch(pi);
            }
            Edit::RenameTab { tab, title } => {
                let (pi, ti) = self.locate_tab(tab)?;
                self.projects[pi].tabs[ti].title = title;
            }
            Edit::Split {
                pane,
                dir,
                cwd,
                account: chosen,
            } => {
                let (pi, ti) = self.locate(pane)?;
                let p = &mut self.projects[pi];
                if p.tabs[ti].root.depth_of(pane).unwrap_or(0) >= MAX_SPLIT_DEPTH {
                    return Err(EditError::Invalid(format!(
                        "pane {pane} is {MAX_SPLIT_DEPTH} splits deep already"
                    )));
                }
                let (owner, account) = p.tabs[ti]
                    .root
                    .find(pane)
                    .map(|x| (x.owner.clone(), x.account.clone()))
                    .unwrap_or_default();
                let mut new = Pane::new(cwd, owner);
                new.account = chosen.or(account);
                p.tabs[ti].root.split(pane, dir, new.clone());
                if !p.hibernated {
                    out.created.push(new);
                }
            }
            Edit::ClosePane { pane } => {
                let (pi, ti) = self.locate(pane)?;
                let p = &mut self.projects[pi];
                let removed = match &p.tabs[ti].root {
                    Node::Pane(only) => {
                        let only = only.clone();
                        p.tabs.remove(ti);
                        only
                    }
                    Node::Split { .. } => p.tabs[ti]
                        .root
                        .remove(pane)
                        .ok_or(EditError::NotFound(pane))?,
                };
                if !p.hibernated {
                    out.removed.push(removed);
                }
                self.drop_if_empty_scratch(pi);
            }
            Edit::BreakPane { pane } => {
                let (pi, ti) = self.locate(pane)?;
                let p = &mut self.projects[pi];
                if matches!(p.tabs[ti].root, Node::Pane(_)) {
                    return Err(EditError::Invalid(format!(
                        "pane {pane} is its tab's only pane"
                    )));
                }
                let moved = p.tabs[ti]
                    .root
                    .remove(pane)
                    .ok_or(EditError::NotFound(pane))?;
                p.tabs.insert(
                    ti + 1,
                    Tab {
                        id: Id::random(),
                        title: String::new(),
                        root: Node::Pane(moved),
                    },
                );
            }
            Edit::SetRatio { pane, ratio } => {
                if !ratio.is_finite() {
                    return Err(EditError::Invalid(format!("ratio {ratio} is not a number")));
                }
                let (pi, ti) = self.locate(pane)?;
                let r = self.projects[pi].tabs[ti]
                    .root
                    .ratio_around(pane)
                    .ok_or(EditError::NoSplit(pane))?;
                *r = ratio.clamp(RATIO_MIN, RATIO_MAX);
            }
            Edit::SetAccount { pane, account } => {
                let (pi, ti) = self.locate(pane)?;
                if let Some(p) = self.projects[pi].tabs[ti].root.find_mut(pane) {
                    p.account = account;
                }
            }
            Edit::SetAgent { pane, agent } => {
                let (pi, ti) = self.locate(pane)?;
                if let Some(p) = self.projects[pi].tabs[ti].root.find_mut(pane) {
                    p.agent = agent;
                }
            }
            Edit::SetCwd { pane, cwd } => {
                let (pi, ti) = self.locate(pane)?;
                if let Some(p) = self.projects[pi].tabs[ti].root.find_mut(pane) {
                    p.cwd = cwd;
                }
            }
            Edit::NewScratch { name, root, owner } => {
                let id = Id::random();
                let pane = Pane::new(root.clone(), owner);
                self.projects.push(Project {
                    id,
                    name,
                    root,
                    hibernated: false,
                    preserve: true,
                    tabs: vec![Tab {
                        id: Id::random(),
                        title: String::new(),
                        root: Node::Pane(pane.clone()),
                    }],
                    clone_source: None,
                    home: false,
                    kept_awake: false,
                    last_used_at: None,
                    auto_hibernate: None,
                    scratch: true,
                    env: BTreeMap::new(),
                });
                out.created.push(pane);
                out.project = Some(id);
            }
            Edit::SetKeptAwake {
                project,
                kept_awake,
            } => {
                self.project_mut(project)?.kept_awake = kept_awake;
            }
            Edit::SetHibernated {
                project,
                hibernated,
            } => {
                let p = self.project_mut(project)?;
                if p.hibernated != hibernated {
                    p.hibernated = hibernated;
                    let panes: Vec<Pane> = p
                        .tabs
                        .iter()
                        .flat_map(|t| t.root.panes())
                        .cloned()
                        .collect();
                    if hibernated {
                        // The app ends what lived in its zmx; a wake
                        // starts every pane here.
                        for t in &mut p.tabs {
                            for pane in t.root.panes_mut() {
                                pane.elsewhere = None;
                            }
                        }
                        out.removed = panes;
                    } else {
                        out.created = panes;
                    }
                }
                out.project = Some(project);
            }
            Edit::ImportProject { mut project } => {
                if let Some(id) = self.clash(&project) {
                    return Err(EditError::Exists(id));
                }
                incoming(&mut project)?;
                if project.hibernated {
                    for t in &mut project.tabs {
                        for pane in t.root.panes_mut() {
                            pane.elsewhere = None;
                        }
                    }
                } else {
                    out.created = project
                        .tabs
                        .iter()
                        .flat_map(|t| t.root.panes())
                        .filter(|p| p.elsewhere.is_none())
                        .cloned()
                        .collect();
                }
                out.project = Some(project.id);
                self.projects.push(project);
            }
            Edit::ReplaceProject { mut project } => {
                let id = project.id;
                let i = self
                    .projects
                    .iter()
                    .position(|p| p.id == id)
                    .ok_or(EditError::NotFound(id))?;
                incoming(&mut project)?;
                let old = self.projects.remove(i);
                // Only the server records a pane's agent; the app's copy
                // carries none, and dropping it would lose its resume. A
                // pane the server ran that the app now runs elsewhere (it
                // launched before a reboot's rebuild finished) has its
                // holder ended: nothing would ever show it.
                let mut ended = Vec::new();
                for t in &mut project.tabs {
                    for pane in t.root.panes_mut() {
                        let Some(was) = old.tabs.iter().find_map(|t| t.root.find(pane.id)) else {
                            continue;
                        };
                        if pane.agent.is_none() {
                            pane.agent = was.agent.clone();
                        }
                        if pane.elsewhere.is_some() && was.elsewhere.is_none() {
                            ended.push(was.clone());
                        }
                    }
                }
                if let Some(clash) = self.clash(&project) {
                    self.projects.insert(i, old);
                    return Err(EditError::Exists(clash));
                }
                self.projects.insert(i, project);
                out.project = Some(id);
                out.removed = ended;
            }
            Edit::MoveToServer { pane } => {
                let (pi, ti) = self.locate(pane)?;
                let p = &mut self.projects[pi];
                let hibernated = p.hibernated;
                let node = p.tabs[ti]
                    .root
                    .find_mut(pane)
                    .ok_or(EditError::NotFound(pane))?;
                if node.elsewhere.take().is_none() {
                    return Err(EditError::Invalid(format!(
                        "pane {pane} is the server's already"
                    )));
                }
                if !hibernated {
                    out.created = vec![node.clone()];
                }
                out.project = Some(p.id);
            }
            Edit::ReleaseProject { project } => {
                let i = self
                    .projects
                    .iter()
                    .position(|p| p.id == project)
                    .ok_or(EditError::NotFound(project))?;
                out.released = Some(Box::new(self.projects.remove(i)));
                out.project = Some(project);
            }
        }
        Ok(out)
    }
}
