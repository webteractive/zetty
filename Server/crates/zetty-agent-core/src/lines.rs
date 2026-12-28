//! The lines the core types into a pane's shell, and the login they run
//! under: the app's `ShellLine`, `RestartRecovery.resumeCommand`,
//! `HandoffWake` and `AgentHandoff.launchLine`, string for string.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zetty_model::agents::{Harness, quote, typeable, valid_session_id};

use crate::accounts::{AccountList, DEFAULT_ID};

/// Ctrl-E then Ctrl-U: whatever sits on the command line is cleared first
/// (bash's Ctrl-U kills only before the cursor, hence the Ctrl-E). Keys typed
/// before a shell was ready were once glued to a resume line (2026-12-28).
pub const CLEAR_PREFIX: &str = "\u{05}\u{15}";

/// What is typed for `line`.
pub fn typed(line: &str) -> Vec<u8> {
    format!("{CLEAR_PREFIX}{line}\r").into_bytes()
}

/// The first message of a conversation woken from a hibernate handoff
/// (`HandoffCompaction.wakeLine`). One line: it is a shell argument.
pub const WAKE_LINE: &str = "This project was hibernated and you are picking it up again from the \
summary above. Tell the person in a sentence or two where things stand, then wait for them.";

/// What a line has to change about the shell it is typed into, so the
/// harness comes back under the login it was running as.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeLogin {
    /// Assigned in front of the harness: an account the shell does not hold.
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    /// Removed for the harness: the shell holds an account and the default
    /// login was running, which is the variable being absent.
    #[serde(default)]
    pub unsetting: Vec<String>,
}

impl ResumeLogin {
    /// `KEY='v' ` assignments, or `env -u KEY ` for the default login; empty
    /// when the shell already is that login. A pair that is not a shell name
    /// and a safe value is dropped, never typed.
    pub fn prefix(&self) -> String {
        let mut out: String = self
            .environment
            .iter()
            .filter(|(k, v)| env_pair_valid(k, v) && shell_name(k) && quotable(v))
            .map(|(k, v)| format!("{k}={} ", quote(v)))
            .collect();
        let mut removals: Vec<&String> = self.unsetting.iter().filter(|k| shell_name(k)).collect();
        removals.sort();
        removals.dedup();
        if !removals.is_empty() {
            out.push_str("env ");
            for k in removals {
                out.push_str(&format!("-u {k} "));
            }
        }
        out
    }
}

/// The app's `EnvDirective.isValid`: neither half blank, no `=` in the key,
/// no control character in either.
fn env_pair_valid(key: &str, value: &str) -> bool {
    let control = |s: &str| s.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7f);
    !key.trim().is_empty()
        && !value.trim().is_empty()
        && !key.contains('=')
        && !control(key)
        && !control(value)
}

/// Text that can be typed and single-quoted for any shell the pane runs:
/// typeable, and free of backslashes, since inside fish's single quotes
/// `\'` and `\\` are escapes and POSIX quoting would not hold there
/// (commit security review of de25fad; zettyd's `start_line` rule).
fn quotable(s: &str) -> bool {
    typeable(s) && !s.contains('\\')
}

/// A name a POSIX shell accepts on the left of an assignment.
fn shell_name(k: &str) -> bool {
    let mut b = k.bytes();
    b.next()
        .is_some_and(|f| f == b'_' || f.is_ascii_alphabetic())
        && b.all(|c| c == b'_' || c.is_ascii_alphanumeric())
}

/// `cd '<dir>' && `, or nothing when it cannot be typed or quoted: the pane
/// already starts there, so the line still works without it (R9).
fn cd_prefix(cwd: Option<&str>) -> String {
    match cwd {
        Some(dir) if quotable(dir) => format!("cd {} && ", quote(dir)),
        _ => String::new(),
    }
}

/// The command a harness starts with (the app's catalog `defaultCommand`),
/// for the two that resume, compact and take a handoff.
fn harness_command(harness: &Harness) -> Option<&'static str> {
    match harness {
        Harness::Claude => Some("claude"),
        Harness::Codex => Some("codex"),
        Harness::Other(_) => None,
    }
}

/// How a resume must adjust the pane's shell for `harness` to come back
/// under the login it was running as (`AgentAccountResolver.resumeLogin`).
/// The shell holds the spawn account's variable, so only a difference
/// between the two needs saying.
pub fn resume_login(
    harness: &Harness,
    running_account: Option<&str>,
    spawned_account: Option<&str>,
    accounts: &AccountList,
) -> ResumeLogin {
    let running = harness_login(harness, running_account, spawned_account, accounts);
    let shell = harness_login(harness, None, spawned_account, accounts);
    if running.0 == shell.0 {
        return ResumeLogin::default();
    }
    match running.1 {
        None => ResumeLogin {
            environment: BTreeMap::new(),
            unsetting: shell.1.map(|(k, _)| k).into_iter().collect(),
        },
        Some((k, v)) => ResumeLogin {
            environment: BTreeMap::from([(k, v)]),
            unsetting: vec![],
        },
    }
}

/// The config folder `harness` keeps its conversations in for this pane's
/// login (the running login, else the spawn one); `None` for the default.
pub fn login_config_dir(
    harness: &Harness,
    running_account: Option<&str>,
    spawned_account: Option<&str>,
    accounts: &AccountList,
) -> Option<String> {
    harness_login(harness, running_account, spawned_account, accounts)
        .1
        .map(|(_, dir)| dir)
}

/// The account id `harness` runs under in this pane (`DEFAULT_ID` for its
/// own login).
pub fn login_account_id(
    harness: &Harness,
    running_account: Option<&str>,
    spawned_account: Option<&str>,
    accounts: &AccountList,
) -> String {
    harness_login(harness, running_account, spawned_account, accounts).0
}

/// `AgentAccountResolver.harnessAccount`: the running override, then the
/// spawn account, each only when it is this harness's; the account's id and
/// its variable, or the default login (no variable).
fn harness_login(
    harness: &Harness,
    running: Option<&str>,
    spawned: Option<&str>,
    accounts: &AccountList,
) -> (String, Option<(String, String)>) {
    for candidate in [running, spawned] {
        // A hook can report the default login in a pane spawned on an
        // account: that is an answer, not a gap to fall through.
        if candidate == Some(DEFAULT_ID) {
            break;
        }
        let Some(account) = candidate.and_then(|id| accounts.get(id)) else {
            continue;
        };
        if &account.harness != harness {
            continue;
        }
        let var = harness
            .config_var()
            .map(|v| (v.to_owned(), account.config_dir.display().to_string()));
        return (account.id.clone(), var);
    }
    (DEFAULT_ID.to_owned(), None)
}

/// The line that resumes `session` (`RestartRecovery.resumeCommand`); `None`
/// for a harness with no verified resume grammar or a session id that could
/// not be typed safely.
pub fn resume_command(
    harness: &Harness,
    session: &str,
    cwd: Option<&str>,
    login: &ResumeLogin,
) -> Option<String> {
    if !valid_session_id(session) {
        return None;
    }
    let id = quote(session);
    let resume = match harness {
        Harness::Claude => format!("claude --resume {id}"),
        Harness::Codex => format!("codex resume {id}"),
        Harness::Other(_) => return None,
    };
    Some(format!("{}{}{resume}", cd_prefix(cwd), login.prefix()))
}

/// A new conversation of `harness` under `login`, in `cwd`.
pub fn fresh_command(harness: &Harness, cwd: Option<&str>, login: &ResumeLogin) -> Option<String> {
    let command = harness_command(harness)?;
    Some(format!("{}{}{command}", cd_prefix(cwd), login.prefix()))
}

/// The resume line with the wake message (`HandoffWake.command`).
pub fn wake_command(
    harness: &Harness,
    session: &str,
    cwd: Option<&str>,
    login: &ResumeLogin,
) -> Option<String> {
    harness_command(harness)?;
    let resume = resume_command(harness, session, cwd, login)?;
    Some(format!("{resume} {}", quote(WAKE_LINE)))
}

/// What the person picks for a pane that left a handoff.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeChoice {
    /// The agent's own conversation, compacted before it was put away.
    #[default]
    Resume,
    /// The same harness under the same login, a new conversation.
    Fresh,
    /// No agent: a shell at the pane's folder.
    Shell,
}

/// How a hibernated pane comes back (`HandoffWake.Plan`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "line", rename_all = "snake_case")]
pub enum WakePlan {
    Resume(String),
    Fresh(String),
    PlainShell,
}

impl WakePlan {
    /// The line to type, if any.
    pub fn line(&self) -> Option<&str> {
        match self {
            WakePlan::Resume(l) | WakePlan::Fresh(l) => Some(l),
            WakePlan::PlainShell => None,
        }
    }
}

/// `HandoffWake.plan`. A conversation the harness no longer has wakes as a
/// new one, since `--resume` would only print "No conversation found"; a
/// pane with no resume line at all stays a plain shell, gone or not.
pub fn wake_plan(
    harness: &Harness,
    session: &str,
    cwd: Option<&str>,
    choice: WakeChoice,
    login: &ResumeLogin,
    conversation_exists: bool,
) -> WakePlan {
    let fresh = || {
        fresh_command(harness, cwd, login)
            .map(WakePlan::Fresh)
            .unwrap_or(WakePlan::PlainShell)
    };
    match choice {
        WakeChoice::Resume => match wake_command(harness, session, cwd, login) {
            None => WakePlan::PlainShell,
            Some(_) if !conversation_exists => fresh(),
            Some(line) => WakePlan::Resume(line),
        },
        WakeChoice::Fresh => fresh(),
        WakeChoice::Shell => WakePlan::PlainShell,
    }
}

/// Where a pane's handoff brief is written: one per pane, so a second
/// handoff replaces it (`AgentHandoff.briefPath`). `pane` is the id as its
/// host writes it: the app's upper-case UUID, zettyd's hex `Id`.
pub fn brief_path(pane: &str, home: &Path) -> PathBuf {
    home.join(".zetty/transfers").join(format!("{pane}.md"))
}

/// What the outgoing agent is asked to do. One line: a newline typed into a
/// harness's box would submit it half-written.
pub fn write_prompt(brief: &Path) -> String {
    format!(
        "Write a handoff brief to {} for a fresh session that will take over this work in this \
         directory. It starts with nothing but that file, so make it self-contained: the goal, what is \
         done and what is verified, decisions made and why, the files involved, anything uncommitted \
         or half-done, open questions, and the exact next step. Markdown, as long as it needs and no \
         longer. Write the file and stop there: this session ends once it exists.",
        brief.display()
    )
}

/// The first prompt of the new session.
pub fn read_prompt(brief: &Path) -> String {
    format!(
        "Read the handoff brief at {}: a previous session working here wrote it for you. \
         Say in a few lines where things stand, then continue with its next step.",
        brief.display()
    )
}

/// The line that starts the new session on its first prompt, under `login`,
/// in `cwd`; `None` for a harness that cannot be handed to or a brief path
/// that cannot be typed.
pub fn launch_line(
    harness: &Harness,
    login: &ResumeLogin,
    cwd: Option<&str>,
    brief: &Path,
) -> Option<String> {
    let command = harness_command(harness)?;
    let path = brief.to_str()?;
    if !quotable(path) {
        return None;
    }
    Some(format!(
        "{}{}{command} {}",
        cd_prefix(cwd),
        login.prefix(),
        quote(&read_prompt(brief))
    ))
}

/// The word on the launch line the new harness's input box is looked for
/// below: the brief's file name.
pub fn launch_marker(brief: &Path) -> String {
    brief
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}
