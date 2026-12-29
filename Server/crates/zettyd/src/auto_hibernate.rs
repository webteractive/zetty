//! `hibernate-after` for the projects zettyd holds itself (every pane a
//! server pane): each pass, a project nobody has used for the set time is
//! put away with handoffs, unless a pane holds work a handoff would lose,
//! or an app shows it. The rules are the agent core's (`auto_hibernate`);
//! what counts as use is an app's word (`AppUse`) and a person typing into
//! one of its panes (the holders' `last_input_unix_ms`).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use zetty_agent_core::auto_hibernate::{
    AutoPass, PASS_EVERY, PASS_STALE, PaneRest, ProjectUse, needs_prompt_box, should_hibernate,
};
use zetty_agent_core::foreground::PaneForeground;
use zetty_agent_core::hibernate::HibernateKind;
use zetty_agent_core::seams::Pane as _;
use zetty_agent_core::transcripts;
use zetty_model::agents::{AgentInfo, AgentState, harness_from_name};
use zetty_model::{Edit, Id, Pane, Project, prompt_box};
use zetty_proto::Msg;

use crate::api::State;
use crate::holder_pane::HolderPane;
use crate::registry::holder_call;
use crate::sessions;

const HOLDER_TIMEOUT: Duration = Duration::from_secs(2);

/// What the apps show and when each project was last used.
#[derive(Default)]
pub struct AutoHibernate {
    /// Connection → the projects its app shows now.
    views: Mutex<HashMap<u64, BTreeSet<Id>>>,
    /// Project → when it was last used, as far as this run of zettyd knows
    /// (the workspace's `last_used_at`, from the app, is the floor).
    used: Mutex<HashMap<Id, f64>>,
    /// Projects whose hibernate under way is this timer's.
    automatic: Mutex<BTreeSet<Id>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_default()
}

impl AutoHibernate {
    /// An app's word: `on_screen` is all that connection's view shows now;
    /// `used` were used since its last word. Either calls off a hibernate
    /// of this timer's, as looking at a project again does in the app.
    pub fn app_use(&self, state: &State, conn: u64, on_screen: &[String], used: &[String]) -> Msg {
        let ids =
            |v: &[String]| -> BTreeSet<Id> { v.iter().filter_map(|s| Id::parse(s)).collect() };
        let (shown, used) = (ids(on_screen), ids(used));
        let at = now();
        {
            let mut stamps = lock(&self.used);
            for id in shown.iter().chain(&used) {
                stamps.insert(*id, at);
            }
        }
        lock(&self.views).insert(conn, shown.clone());
        let back: Vec<Id> = {
            let mut automatic = lock(&self.automatic);
            let back: Vec<Id> = automatic
                .iter()
                .filter(|id| shown.contains(id) || used.contains(id))
                .copied()
                .collect();
            for id in &back {
                automatic.remove(id);
            }
            back
        };
        for id in back {
            state.hibernations.cancel(id);
        }
        Msg::Reported
    }

    /// The connection is gone, and with it what its app showed.
    pub fn forget_view(&self, conn: u64) {
        lock(&self.views).remove(&conn);
    }

    fn on_screen(&self) -> BTreeSet<Id> {
        lock(&self.views).values().flatten().copied().collect()
    }

    /// When `p` was last used: what is known, or now for a project seen
    /// for the first time, which gets a whole window.
    fn used_at(&self, p: &Project, at: f64) -> f64 {
        let mut used = lock(&self.used);
        let known = used
            .get(&p.id)
            .copied()
            .into_iter()
            .chain(p.last_used_at)
            .reduce(f64::max);
        match known {
            Some(t) => t,
            None => {
                used.insert(p.id, at);
                at
            }
        }
    }

    fn note_use(&self, project: Id, at: f64) {
        let mut used = lock(&self.used);
        let t = used.entry(project).or_insert(at);
        *t = t.max(at);
    }
}

/// How often a pass runs: `PASS_EVERY`, or `ZETTY_AUTO_HIBERNATE_TICK_SECS`
/// for tests (debug builds only).
fn every() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(s) = std::env::var("ZETTY_AUTO_HIBERNATE_TICK_SECS")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|s| *s > 0.0)
    {
        return Duration::from_secs_f64(s);
    }
    Duration::from_secs_f64(PASS_EVERY)
}

pub async fn run(state: Arc<State>) {
    loop {
        tokio::time::sleep(every()).await;
        let after = state.settings.hibernate_after();
        if after <= 0.0 {
            continue;
        }
        if tokio::time::timeout(Duration::from_secs_f64(PASS_STALE), pass(&state, after))
            .await
            .is_err()
        {
            eprintln!("zettyd: hibernate-after: a pass gave up after {PASS_STALE} s");
        }
    }
}

/// The project's panes, when every one is this server's: a project with
/// panes elsewhere is the app's to hibernate.
fn held(p: &Project) -> Option<Vec<Pane>> {
    let panes: Vec<Pane> = p
        .tabs
        .iter()
        .flat_map(|t| t.root.panes())
        .cloned()
        .collect();
    (!panes.is_empty() && panes.iter().all(|q| q.elsewhere.is_none())).then_some(panes)
}

/// The latest a person typed into any of `panes`, in seconds since 1970.
fn last_input(holders: &Path, panes: &[Pane]) -> Option<f64> {
    panes
        .iter()
        .filter_map(
            |q| match holder_call(holders, &q.session, Msg::Info, HOLDER_TIMEOUT) {
                Ok(Msg::InfoReply(info)) => info.last_input_unix_ms,
                _ => None,
            },
        )
        .max()
        .map(|ms| ms as f64 / 1000.0)
}

async fn pass(state: &Arc<State>, after: f64) {
    let ws = state.workspace.workspace();
    let at = now();
    let shown = state.auto.on_screen();
    let holders = state.registry.holders().to_path_buf();
    let mut uses = Vec::new();
    let mut panes_of: HashMap<Id, Vec<Pane>> = HashMap::new();
    // A scratch terminal is never hibernated: it ends instead.
    for p in ws.projects.iter().filter(|p| !p.hibernated && !p.scratch) {
        let Some(panes) = held(p) else { continue };
        // Typing is use, and ends being kept awake (the core's note_input).
        let typed = {
            let (holders, panes) = (holders.clone(), panes.clone());
            tokio::task::spawn_blocking(move || last_input(&holders, &panes))
                .await
                .ok()
                .flatten()
        };
        let mut kept_awake = p.kept_awake;
        if let Some(t) = typed.filter(|t| *t > state.auto.used_at(p, at)) {
            state.auto.note_use(p.id, t);
            if kept_awake {
                kept_awake = false;
                let edit = Edit::SetKeptAwake {
                    project: p.id,
                    kept_awake: false,
                };
                let _ = state
                    .workspace
                    .edit(&state.registry, &state.holder_exe, edit)
                    .await;
            }
        }
        if shown.contains(&p.id) {
            state.auto.note_use(p.id, at);
        }
        uses.push(ProjectUse {
            id: p.id.to_string(),
            is_home: p.home,
            active: false,
            hibernated: p.hibernated,
            auto_disabled: state.project_settings.auto_disabled(p),
            kept_awake,
            on_screen: shown.contains(&p.id),
            last_used_at: Some(state.auto.used_at(p, at)),
            preparing: state.hibernations.preparing(p.id),
        });
        panes_of.insert(p.id, panes);
    }
    // Once the app has handed hibernation over, its Home stands beside
    // these projects whether or not Home is one of them: a lone Server
    // Project is not the only project there is.
    let app_home = state
        .owns_hibernation
        .load(std::sync::atomic::Ordering::SeqCst)
        && !ws.projects.iter().any(|p| p.home);
    let pass = AutoPass {
        after,
        project_count: ws.projects.len() + usize::from(app_home),
    };
    for id in pass.candidates(&uses, at) {
        let (Some(project), Some(use_)) =
            (Id::parse(&id), uses.iter().find(|u| u.id == id).cloned())
        else {
            continue;
        };
        let panes = panes_of.remove(&project).unwrap_or_default();
        let read: Vec<(Pane, Option<AgentState>, Option<AgentInfo>)> = panes
            .into_iter()
            .map(|q| {
                let board = state.agents.status_of(q.id);
                let agent = board
                    .as_ref()
                    .and_then(|b| {
                        Some(AgentInfo {
                            harness: b.harness.clone(),
                            session: b.session.clone()?,
                            cwd: b.cwd.clone(),
                            config: b.config.clone(),
                        })
                    })
                    .or_else(|| q.agent.clone());
                (q, board.map(|b| b.state), agent)
            })
            .collect();
        let rests = {
            let holders = holders.clone();
            tokio::task::spawn_blocking(move || {
                let home = PathBuf::from(sessions::home());
                read.iter()
                    .map(|(q, status, agent)| rest(&holders, &home, q, *status, agent.as_ref()))
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default()
        };
        if !should_hibernate(&use_, &rests, after, now()) {
            continue;
        }
        lock(&state.auto.automatic).insert(project);
        let answer = crate::hibernate::hibernate(
            state,
            &id,
            state.settings.handoffs(),
            None,
            HibernateKind::Automatic,
        )
        .await;
        if let Msg::Error { message, .. } = answer {
            lock(&state.auto.automatic).remove(&project);
            eprintln!("zettyd: hibernate-after: {id} left awake: {message}");
        }
    }
    // Runs that ended are no longer this timer's.
    lock(&state.auto.automatic).retain(|id| state.hibernations.preparing(*id));
}

/// One pane, read as a pass needs it; its box only when that could change
/// the answer.
fn rest(
    holders: &Path,
    home: &Path,
    pane: &Pane,
    status: Option<AgentState>,
    agent: Option<&AgentInfo>,
) -> PaneRest {
    let handle = HolderPane {
        holders: holders.to_path_buf(),
        session: pane.session.clone(),
    };
    let front = handle.foreground();
    let background_work = matches!(front, PaneForeground::Tool { .. }) && handle.detached_work();
    let mut r = PaneRest {
        front,
        status,
        background_work,
        prompt_box_empty: None,
        transcript_at: agent.and_then(|a| transcripts::modification_date(home, a)),
    };
    if needs_prompt_box(&r)
        && let PaneForeground::Tool { name, .. } = &r.front
        && let Some(harness) = harness_from_name(name)
    {
        r.prompt_box_empty = handle
            .screen()
            .ok()
            .map(|vt| prompt_box::box_is_empty(&vt, &harness));
    }
    r
}
