//! `Wake`: a hibernated project's sessions start again, and each pane with
//! a handoff gets its agent back from it as picked: resumed, started
//! afresh, or (`shell`) not at all; a pane without one wakes as a shell
//! (W1). A handoff whose line is typed is kept, marked with the choice,
//! until its agent is back (its first hook report, or seen in front after
//! `CONSUME_BACKSTOP`): a zettyd stopped before the line went types it at
//! its next start (W3). `WakePane` brings the project back as one pane,
//! started from one waiting handoff, fresh or as a shell (W2).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zetty_agent_core::lines::{WakeChoice, resume_login};
use zetty_agent_core::records::{HandoffRecord, RecordStore};
use zetty_agent_core::seams::SystemClock;
use zetty_agent_core::transcripts;
use zetty_agent_core::wake::{
    CONSUME_BACKSTOP, PaneStart, RecordAfter, WakeLine, WakeTyping, apply_wake, consumes_on_event,
    plan_one_pane, plan_pane, record_after, type_wake_line, unmark, waiting_handoffs,
};
use zetty_model::agents::{Harness, harness_from_name};
use zetty_model::{Edit, Id, Pane};
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;
use crate::hibernate;
use crate::holder_pane::HolderPane;
use crate::{pane_handoff, sessions};

/// One wake of a project at a time, and the panes whose woken agent is
/// not back yet.
#[derive(Default)]
pub struct Wakes {
    /// A second wake that arrives while one runs (`zetty-rs send` to two
    /// panes of a hibernated project) waits for it, then finds the project
    /// awake and types nothing: both would otherwise type each agent's
    /// line, the second into the agent the first started.
    locks: Mutex<HashMap<Id, Arc<tokio::sync::Mutex<()>>>>,
    /// Pane → the harness its record brings back.
    waking: Mutex<HashMap<Id, Harness>>,
}

impl Wakes {
    fn of(&self, project: Id) -> Arc<tokio::sync::Mutex<()>> {
        let mut all = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        all.entry(project).or_default().clone()
    }

    fn waking(&self) -> std::sync::MutexGuard<'_, HashMap<Id, Harness>> {
        self.waking.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

fn home() -> PathBuf {
    PathBuf::from(sessions::home())
}

fn holder(state: &State, pane: &Pane) -> HolderPane {
    HolderPane {
        holders: state.registry.holders().to_path_buf(),
        session: pane.session.clone(),
    }
}

/// A pane's line, typed once its new shell is in front and holds still
/// (never into anything else), then watched until its agent is back: its
/// first hook report, or `CONSUME_BACKSTOP` after the line went, whatever
/// is in front then. An agent already in front spends its record; a line
/// no shell came for puts its record back to waiting, so no later start
/// types it into a shell somebody is using.
fn type_line(state: &Arc<State>, pane: &Pane, line: String, harness: Option<Harness>) {
    if let Some(h) = &harness {
        state.wakes.waking().insert(pane.id, h.clone());
    }
    let (st, pane) = (state.clone(), pane.clone());
    tokio::spawn(async move {
        let handle = holder(&st, &pane);
        let typing =
            tokio::task::spawn_blocking(move || type_wake_line(&handle, &SystemClock, &line))
                .await
                .unwrap_or(WakeTyping::NoShell);
        match record_after(typing) {
            RecordAfter::Watch => {}
            RecordAfter::Spend => {
                spend(&st, pane.id).await;
                return;
            }
            RecordAfter::Unmark => {
                eprintln!(
                    "zettyd: wake: {} left as it was: its shell was not in front",
                    pane.session
                );
                st.wakes.waking().remove(&pane.id);
                let records = hibernate::store(&st.state_root);
                let surface = pane.id.to_string();
                let _ = tokio::task::spawn_blocking(move || unmark(&records, &surface)).await;
                return;
            }
        }
        if harness.is_some() {
            // Typed: kept past this, a later start would type it again
            // into a shell somebody is using.
            tokio::time::sleep(backstop()).await;
            spend(&st, pane.id).await;
        }
    });
}

/// `CONSUME_BACKSTOP`; 3 s for tests (`ZETTY_HANDOFF_TIMING=test`, debug
/// builds only).
fn backstop() -> Duration {
    #[cfg(debug_assertions)]
    if std::env::var("ZETTY_HANDOFF_TIMING").as_deref() == Ok("test") {
        return Duration::from_secs(3);
    }
    Duration::from_secs_f64(CONSUME_BACKSTOP)
}

async fn spend(state: &Arc<State>, pane: Id) {
    if state.wakes.waking().remove(&pane).is_none() {
        return;
    }
    let records = hibernate::store(&state.state_root);
    let _ = tokio::task::spawn_blocking(move || records.remove(&pane.to_string())).await;
}

/// A hook report from a pane: a woken agent is back, and its handoff is
/// spent.
pub async fn observe(state: &Arc<State>, pane: Id) {
    let waking = state.wakes.waking().contains_key(&pane);
    // zettyd hears no startup replay: every report is live.
    if consumes_on_event(waking, false) {
        spend(state, pane).await;
    }
}

fn parse_choice(mode: &str) -> Result<WakeChoice, Msg> {
    match mode {
        "resume" => Ok(WakeChoice::Resume),
        "fresh" => Ok(WakeChoice::Fresh),
        "shell" => Ok(WakeChoice::Shell),
        other => Err(error(
            ErrorCode::Unsupported,
            format!("wake takes resume, fresh or shell, not {other:?}"),
        )),
    }
}

fn panes_of(p: &zetty_model::Project) -> Vec<Pane> {
    p.tabs
        .iter()
        .flat_map(|t| t.root.panes())
        .cloned()
        .collect()
}

/// The login a record's agent comes back under, and whether its
/// conversation is still there to resume.
fn login_and_exists(
    record: &HandoffRecord,
    pane: &Pane,
    accounts: &zetty_agent_core::accounts::AccountList,
    model_accounts: &[zetty_model::accounts::Account],
) -> (zetty_agent_core::lines::ResumeLogin, bool) {
    let login = resume_login(
        &record.agent,
        record.account_id.as_deref(),
        pane.account.as_deref(),
        accounts,
    );
    let exists = transcripts::conversation_exists(&home(), &record.agent_info(), model_accounts);
    (login, exists)
}

pub async fn wake(state: &Arc<State>, project: &str, mode: &str) -> Msg {
    let choice = match parse_choice(mode) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let Some(id) = Id::parse(project) else {
        return error(ErrorCode::BadName, format!("not a project id: {project}"));
    };
    // A hibernate still writing its handoffs is called off instead.
    if state.hibernations.cancel(id) {
        return Msg::Woke { agents: 0 };
    }
    let lock = state.wakes.of(id);
    let (_waking, waited) = match lock.clone().try_lock_owned() {
        Ok(guard) => (guard, false),
        Err(_) => (lock.lock_owned().await, true),
    };
    let ws = state.workspace.workspace();
    let Some(p) = ws.projects.iter().find(|p| p.id == id) else {
        return error(ErrorCode::NotFound, format!("no project {project}"));
    };
    if !p.hibernated && waited {
        // Woken by the wake this one waited for.
        return Msg::Woke { agents: 0 };
    }
    if !p.hibernated {
        return error(
            ErrorCode::Unsupported,
            format!("{} is not hibernated", p.name),
        );
    }
    let panes = panes_of(p);
    for pane in &panes {
        state.agents.forget(pane.id);
    }
    let accounts = pane_handoff::ctx(state).accounts.clone();
    let model_accounts = state.workspace.accounts().all();
    let records = hibernate::store(&state.state_root);
    // Each pane's line, and the record marked (or spent, for a shell):
    // files and transcript stores, off the async threads.
    let planned = {
        let panes = panes.clone();
        tokio::task::spawn_blocking(move || {
            panes
                .into_iter()
                .filter(|pane| pane.elsewhere.is_none())
                .filter_map(|pane| {
                    let r = records.load(&pane.id.to_string())?;
                    let (login, exists) = login_and_exists(&r, &pane, &accounts, &model_accounts);
                    let line = plan_pane(Some(&r), Some(choice), &login, exists);
                    apply_wake(&records, &r, choice, &line);
                    Some((pane, line, r.agent))
                })
                .collect::<Vec<_>>()
        })
    };
    let lines = match planned.await {
        Ok(lines) => lines,
        Err(e) => return error(ErrorCode::Internal, e.to_string()),
    };
    let edit = |e| state.workspace.edit(&state.registry, &state.holder_exe, e);
    if choice == WakeChoice::Shell {
        for pane in panes.iter().filter(|p| p.agent.is_some()) {
            if let Err(e) = edit(Edit::SetAgent {
                pane: pane.id,
                agent: None,
            })
            .await
            {
                return e;
            }
        }
    }
    if let Err(e) = edit(Edit::SetHibernated {
        project: id,
        hibernated: false,
    })
    .await
    {
        return e;
    }
    let mut typed = 0;
    for (pane, line, harness) in lines {
        if let WakeLine::Agent { line, .. } = line {
            typed += 1;
            type_line(state, &pane, line, Some(harness));
        }
    }
    Msg::Woke { agents: typed }
}

/// `WakePane`: the project comes back as `pane` alone, started as `start`
/// says; the handoffs not picked wait to be.
pub async fn wake_pane(state: &Arc<State>, project: &str, pane: &str, start: &str) -> Msg {
    let (Some(id), Some(keep)) = (Id::parse(project), Id::parse(pane)) else {
        return error(ErrorCode::BadName, "not a project and pane id");
    };
    let lock = state.wakes.of(id);
    let _waking = lock.lock_owned().await;
    let ws = state.workspace.workspace();
    let Some(p) = ws.projects.iter().find(|p| p.id == id) else {
        return error(ErrorCode::NotFound, format!("no project {project}"));
    };
    if !p.hibernated {
        return error(
            ErrorCode::Unsupported,
            format!("{} is not hibernated", p.name),
        );
    }
    let panes = panes_of(p);
    let Some(kept) = panes.iter().find(|q| q.id == keep).cloned() else {
        return error(
            ErrorCode::NotFound,
            format!("pane {pane} is not one of project \"{}\"'s panes", p.name),
        );
    };
    if let Some(host) = &kept.elsewhere {
        return error(ErrorCode::Refused, crate::agents::lives_elsewhere(host));
    }
    let ids: Vec<String> = panes.iter().map(|q| q.id.to_string()).collect();
    let records = hibernate::store(&state.state_root);
    let waiting = {
        let (records, project, ids) = (records.clone(), id.to_string(), ids.clone());
        tokio::task::spawn_blocking(move || {
            let set: BTreeSet<String> = ids.into_iter().collect();
            waiting_handoffs(&records.all(), &project, &set)
        })
        .await
        .unwrap_or_default()
    };
    let start = match start.split_once(':') {
        Some(("handoff", r)) => match picked(&waiting, r) {
            Some(w) => PaneStart::Handoff(w.surface.clone()),
            None => {
                return error(
                    ErrorCode::NotFound,
                    format!(
                        "no handoff of pane {r} is waiting in project \"{}\"",
                        p.name
                    ),
                );
            }
        },
        Some(("fresh", h)) => match harness_from_name(h) {
            Some(h @ (Harness::Claude | Harness::Codex)) => PaneStart::Fresh(h),
            _ => {
                return error(
                    ErrorCode::Unsupported,
                    format!("a pane starts fresh with claude or codex, not {h:?}"),
                );
            }
        },
        None if start == "shell" => PaneStart::Shell,
        _ => {
            return error(
                ErrorCode::Unsupported,
                format!("a pane starts as handoff:<pane>, fresh:<harness> or shell, not {start:?}"),
            );
        }
    };
    let accounts = pane_handoff::ctx(state).accounts.clone();
    let model_accounts = state.workspace.accounts().all();
    let plan = {
        let (records, kept, keep) = (records.clone(), kept.clone(), keep.to_string());
        tokio::task::spawn_blocking(move || {
            let picked = match &start {
                PaneStart::Handoff(s) => waiting.iter().find(|w| &w.surface == s),
                _ => None,
            };
            let (login, exists) = match picked {
                Some(r) => login_and_exists(r, &kept, &accounts, &model_accounts),
                None => Default::default(),
            };
            let plan = plan_one_pane(&ids, &waiting, &start, &keep, &login, exists);
            // Filed under a new id, a handoff not picked is not overwritten
            // the next time the kept pane hands off.
            for (old, new) in &plan.rekey {
                if let Some(mut r) = records.load(old) {
                    r.surface = new.clone();
                    if records.save(&r).is_ok() {
                        records.remove(old);
                    }
                }
            }
            plan
        })
        .await
    };
    let Ok(plan) = plan else {
        return error(ErrorCode::Internal, "the wake could not be planned");
    };
    let edit = |e| state.workspace.edit(&state.registry, &state.holder_exe, e);
    for q in panes.iter().filter(|q| q.id != keep) {
        if let Err(e) = edit(Edit::ClosePane { pane: q.id }).await {
            return e;
        }
    }
    state.agents.forget(keep);
    if let Err(e) = edit(Edit::SetHibernated {
        project: id,
        hibernated: false,
    })
    .await
    {
        return e;
    }
    // The picked handoff, now the project is back: on its way back under
    // the kept pane, spent once its agent is (a shell spends it now).
    let harness = match plan.remove_record.clone() {
        Some(picked) => {
            let (records, keep, agent) = (
                records.clone(),
                keep.to_string(),
                matches!(plan.line, WakeLine::Agent { .. }),
            );
            tokio::task::spawn_blocking(move || {
                let r = records.load(&picked)?;
                if !agent {
                    records.remove(&picked);
                    return None;
                }
                let mut back = r.clone();
                back.surface = keep.clone();
                back.wake = Some(WakeChoice::Resume);
                records.save(&back).ok()?;
                if picked != keep {
                    records.remove(&picked);
                }
                Some(r.agent)
            })
            .await
            .ok()
            .flatten()
        }
        None => None,
    };
    match plan.line {
        WakeLine::Agent { line, .. } => {
            type_line(state, &kept, line, harness);
            Msg::Woke { agents: 1 }
        }
        WakeLine::Shell => Msg::Woke { agents: 0 },
    }
}

/// The waiting handoff `r` names: its pane's whole id, or a prefix of 8
/// characters or more (as `status` prints it) that names only it.
fn picked<'a>(waiting: &'a [HandoffRecord], r: &str) -> Option<&'a HandoffRecord> {
    let r = r.to_ascii_lowercase();
    let mut found = waiting.iter().filter(|w| {
        let id = w.surface.to_ascii_lowercase();
        id == r || (r.len() >= 8 && id.starts_with(&r))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// `DeleteHandoff`: a waiting handoff thrown away.
pub async fn delete_handoff(state: &Arc<State>, pane: &str) -> Msg {
    let records: RecordStore = hibernate::store(&state.state_root);
    let pane = pane.to_owned();
    let gone = tokio::task::spawn_blocking(move || {
        let found = records
            .all()
            .into_iter()
            .find(|r| r.surface.eq_ignore_ascii_case(&pane));
        if let Some(r) = &found {
            records.remove(&r.surface);
        }
        found.is_some()
    })
    .await
    .unwrap_or(false);
    if !gone {
        return error(ErrorCode::NotFound, "no handoff of that pane is waiting");
    }
    state.hibernations.touched();
    Msg::Edited {
        seq: state.workspace.workspace().seq,
        applied: serde_json::json!({}),
    }
}

/// `GetHandoffs`: the project's records, as the bridge writes them.
pub async fn handoffs_of(state: &Arc<State>, project: &str) -> Msg {
    let Some(id) = Id::parse(project) else {
        return error(ErrorCode::BadName, format!("not a project id: {project}"));
    };
    let records: RecordStore = hibernate::store(&state.state_root);
    let project = id.to_string();
    let found = tokio::task::spawn_blocking(move || {
        records
            .all()
            .into_iter()
            .filter(|r| r.project.as_deref() == Some(project.as_str()))
            .filter_map(|r| serde_json::to_value(&r).ok())
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    Msg::HandoffList { records: found }
}

/// `TakeHandoff`: a handoff left waiting on an awake project, started in a
/// new pane on `account`'s login. The line is planned as the app core's
/// `PlanWake` plans it, and the record is spent: the new pane is the
/// app's, and zettyd types nothing into it.
pub async fn take_handoff(state: &Arc<State>, pane: &str, account: Option<&str>) -> Msg {
    let records: RecordStore = hibernate::store(&state.state_root);
    let accounts = pane_handoff::ctx(state).accounts.clone();
    let model_accounts = state.workspace.accounts().all();
    let (pane, account) = (pane.to_owned(), account.map(str::to_owned));
    let taken = tokio::task::spawn_blocking(move || {
        let r = records
            .all()
            .into_iter()
            .find(|r| r.surface.eq_ignore_ascii_case(&pane))?;
        let login = resume_login(
            &r.agent,
            r.account_id.as_deref(),
            account.as_deref(),
            &accounts,
        );
        let exists = transcripts::conversation_exists(&home(), &r.agent_info(), &model_accounts);
        let line = plan_pane(Some(&r), Some(WakeChoice::Resume), &login, exists);
        records.remove(&r.surface);
        Some(line)
    })
    .await
    .ok()
    .flatten();
    let Some(line) = taken else {
        return error(ErrorCode::NotFound, "no handoff of that pane is waiting");
    };
    state.hibernations.touched();
    match line {
        WakeLine::Agent { line, resuming } => Msg::HandoffLine {
            line: Some(line),
            resuming,
        },
        WakeLine::Shell => Msg::HandoffLine {
            line: None,
            resuming: false,
        },
    }
}

/// At start: a wake line a stopped zettyd had not typed yet is typed now,
/// once, into each awake pane whose record is on its way back (W3). An
/// agent already in front is left alone.
pub fn retype_at_start(state: &Arc<State>) {
    let ws = state.workspace.workspace();
    let records = hibernate::store(&state.state_root);
    let accounts = pane_handoff::ctx(state).accounts.clone();
    let model_accounts = state.workspace.accounts().all();
    let panes: Vec<Pane> = ws
        .projects
        .iter()
        .filter(|p| !p.hibernated)
        .flat_map(panes_of)
        .filter(|q| q.elsewhere.is_none())
        .collect();
    let st = state.clone();
    tokio::spawn(async move {
        let planned = tokio::task::spawn_blocking(move || {
            panes
                .into_iter()
                .filter_map(|pane| {
                    let r = records.load(&pane.id.to_string())?;
                    r.wake?;
                    let (login, exists) = login_and_exists(&r, &pane, &accounts, &model_accounts);
                    match plan_pane(Some(&r), None, &login, exists) {
                        WakeLine::Agent { line, .. } => Some((pane, line, r.agent)),
                        WakeLine::Shell => None,
                    }
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        for (pane, line, harness) in planned {
            type_line(&st, &pane, line, Some(harness));
        }
    });
}
