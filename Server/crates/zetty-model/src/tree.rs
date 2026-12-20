//! A tab's split tree.

use serde::{Deserialize, Serialize};

use crate::agents::AgentInfo;
use crate::id::Id;

pub const RATIO_MIN: f64 = 0.05;
pub const RATIO_MAX: f64 = 0.95;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dir {
    /// Side by side.
    Horizontal,
    /// One above the other.
    Vertical,
}

/// Who keeps a pane's session alive: the server, or the client that made
/// it (scratch panes, preserve-sessions off), whose panes end when it is
/// gone for good.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    #[default]
    Server,
    Client(String),
}

/// Where a pane taken from the app still lives until it next restarts or
/// hibernates. The server never starts, ends, probes or types into it: the
/// app keeps it, and says when it has moved (`Edit::MoveToServer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Elsewhere {
    /// A zmx session of the app's: its name and the zmx that runs it.
    Zmx { session: String, binary: String },
    /// A pane the app runs itself (preserve-sessions off).
    App,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub id: Id,
    pub cwd: String,
    /// The holder's session name: `p-` and the first 12 hex digits of the id.
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default)]
    pub owner: Owner,
    /// The agent last running in the pane, kept so it can be resumed after
    /// a reboot; cleared when the agent ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentInfo>,
    /// Set while the pane still lives in zmx or the app (see `Elsewhere`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elsewhere: Option<Elsewhere>,
    /// The app's `workingDir`, where it started the pane, for a pane that
    /// came from the app with a `currentDirectory` too (then `cwd`): kept
    /// only to write the app's format back as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_working_dir: Option<String>,
}

impl Pane {
    pub fn new(cwd: String, owner: Owner) -> Pane {
        let id = Id::random();
        let session = format!("p-{}", &id.to_string()[..12]);
        Pane {
            id,
            cwd,
            session,
            account: None,
            owner,
            agent: None,
            elsewhere: None,
            app_working_dir: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
// A tab's tree holds a few panes, never many: boxing each pane would cost
// every match in the server for a few hundred bytes.
#[allow(clippy::large_enum_variant)]
pub enum Node {
    Pane(Pane),
    Split {
        dir: Dir,
        /// A Double, as the app keeps it, so no digit is lost going
        /// through the server.
        ratio: f64,
        first: Box<Node>,
        second: Box<Node>,
    },
}

impl Node {
    pub fn panes(&self) -> Vec<&Pane> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    /// How many splits nest here at most, one inside another.
    pub fn depth(&self) -> usize {
        match self {
            Node::Pane(_) => 0,
            Node::Split { first, second, .. } => 1 + first.depth().max(second.depth()),
        }
    }

    /// How many splits the pane `id` sits inside.
    pub fn depth_of(&self, id: Id) -> Option<usize> {
        match self {
            Node::Pane(p) => (p.id == id).then_some(0),
            Node::Split { first, second, .. } => first
                .depth_of(id)
                .or_else(|| second.depth_of(id))
                .map(|d| d + 1),
        }
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a Pane>) {
        match self {
            Node::Pane(p) => out.push(p),
            Node::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }

    /// Clamps every split's ratio into `RATIO_MIN..=RATIO_MAX`; one that
    /// is not a finite number is an error.
    pub fn fit_ratios(&mut self) -> Result<(), String> {
        if let Node::Split {
            ratio,
            first,
            second,
            ..
        } = self
        {
            if !ratio.is_finite() {
                return Err(format!("a split ratio is not a number: {ratio}"));
            }
            *ratio = ratio.clamp(RATIO_MIN, RATIO_MAX);
            first.fit_ratios()?;
            second.fit_ratios()?;
        }
        Ok(())
    }

    pub fn panes_mut(&mut self) -> Vec<&mut Pane> {
        match self {
            Node::Pane(p) => vec![p],
            Node::Split { first, second, .. } => {
                let mut out = first.panes_mut();
                out.extend(second.panes_mut());
                out
            }
        }
    }

    pub fn find(&self, id: Id) -> Option<&Pane> {
        self.panes().into_iter().find(|p| p.id == id)
    }

    pub fn find_mut(&mut self, id: Id) -> Option<&mut Pane> {
        match self {
            Node::Pane(p) => (p.id == id).then_some(p),
            Node::Split { first, second, .. } => match first.find_mut(id) {
                Some(p) => Some(p),
                None => second.find_mut(id),
            },
        }
    }

    /// Replaces the leaf `id` with a split of it and `new`. False if absent.
    pub(crate) fn split(&mut self, id: Id, dir: Dir, new: Pane) -> bool {
        match self {
            Node::Pane(p) if p.id == id => {
                let old = std::mem::replace(self, Node::Pane(new.clone()));
                *self = Node::Split {
                    dir,
                    ratio: 0.5,
                    first: Box::new(old),
                    second: Box::new(Node::Pane(new)),
                };
                true
            }
            Node::Pane(_) => false,
            Node::Split { first, second, .. } => {
                first.split(id, dir, new.clone()) || second.split(id, dir, new)
            }
        }
    }

    /// Removes the leaf `id` from below this node, promoting its sibling.
    /// Returns the removed pane. The caller handles a root leaf.
    pub(crate) fn remove(&mut self, id: Id) -> Option<Pane> {
        let Node::Split { first, second, .. } = self else {
            return None;
        };
        let is = |n: &Node| matches!(n, Node::Pane(p) if p.id == id);
        if is(first) || is(second) {
            let (gone, keep) = if is(first) {
                (first, second)
            } else {
                (second, first)
            };
            let Node::Pane(pane) = (**gone).clone() else {
                unreachable!()
            };
            let keep = std::mem::replace(&mut **keep, Node::Pane(pane.clone()));
            *self = keep;
            return Some(pane);
        }
        match first.remove(id) {
            Some(p) => Some(p),
            None => second.remove(id),
        }
    }

    /// The ratio of the split that directly holds the leaf `id`.
    pub(crate) fn ratio_around(&mut self, id: Id) -> Option<&mut f64> {
        let Node::Split {
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return None;
        };
        let holds = |n: &Node| matches!(n, Node::Pane(p) if p.id == id);
        if holds(first) || holds(second) {
            return Some(ratio);
        }
        match first.ratio_around(id) {
            Some(r) => Some(r),
            None => second.ratio_around(id),
        }
    }
}
