//! A machine's agent accounts, from whichever file this Mac keeps (one list
//! per Mac): the app's `agent-accounts.json` (`AgentAccountsFile`: keys
//! `schemaVersion`, `accounts[].{id, name, colorID, directory, agentID,
//! lastKnownEmail, lastKnownOrg}`, the folder tilde-abbreviated) or zettyd's
//! `accounts.json` (`zetty_model::accounts::Account`). And the handoff's
//! targets (`AgentHandoff.resolve`, `targets`, `handle`).

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zetty_model::agents::Harness;

/// The account id that means a harness's own default login.
pub const DEFAULT_ID: &str = "@default";

/// A named login of a harness: its config folder, set through the
/// harness's variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub harness: Harness,
    pub name: String,
    /// Absolute, tilde expanded.
    pub config_dir: PathBuf,
}

impl Account {
    /// The app's `claude-<account>` command (`AccountShim.name`).
    pub fn shim_name(&self) -> String {
        format!(
            "{}-{}",
            String::from(self.harness.clone()),
            slug(&self.name)
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountList(pub Vec<Account>);

#[derive(Deserialize)]
struct AppFile {
    #[serde(default)]
    accounts: Vec<AppAccount>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppAccount {
    id: String,
    name: String,
    directory: String,
    #[serde(rename = "agentID", default = "claude_id")]
    agent_id: String,
}

fn claude_id() -> String {
    "claude".into()
}

impl AccountList {
    /// The app's `agent-accounts.json`.
    pub fn load_app(path: &Path, home: &Path) -> io::Result<AccountList> {
        let bytes = std::fs::read(path)?;
        let file: AppFile = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(AccountList(
            file.accounts
                .into_iter()
                .map(|a| Account {
                    harness: Harness::from(a.agent_id),
                    config_dir: canonical(&a.directory, home),
                    id: a.id,
                    name: a.name,
                })
                .collect(),
        ))
    }

    /// zettyd's `accounts.json`.
    pub fn load_server(path: &Path) -> io::Result<AccountList> {
        let bytes = std::fs::read(path)?;
        let list: Vec<zetty_model::accounts::Account> = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(AccountList(
            list.into_iter()
                .map(|a| Account {
                    id: a.id,
                    harness: a.harness,
                    name: a.name,
                    config_dir: PathBuf::from(a.config_dir),
                })
                .collect(),
        ))
    }

    /// The app's file when this Mac has one, else zettyd's, else none.
    pub fn for_this_machine(app: &Path, server: &Path, home: &Path) -> AccountList {
        if app.exists() {
            return AccountList::load_app(app, home).unwrap_or_default();
        }
        AccountList::load_server(server).unwrap_or_default()
    }

    pub fn get(&self, id: &str) -> Option<&Account> {
        self.0.iter().find(|a| a.id == id)
    }
}

/// `AgentAccountSupport.canonical` without the `..` folding the app's paths
/// never need here: the tilde expanded and a trailing slash dropped.
fn canonical(dir: &str, home: &Path) -> PathBuf {
    let expanded = if dir == "~" {
        home.to_path_buf()
    } else if let Some(rest) = dir.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(dir)
    };
    let s = expanded.to_string_lossy();
    PathBuf::from(if s.len() > 1 {
        s.trim_end_matches('/')
    } else {
        &s
    })
}

/// `CloneSupport.slug`: ASCII letters and digits, lower-cased, runs of
/// anything else one dash, none leading or trailing.
fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    out
}

/// Which harness a handed-off session runs, and under which login.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub harness: Harness,
    /// `DEFAULT_ID` for the harness's own login.
    pub account_id: String,
}

/// One entry of the handoff menu: the name `resolve_target` takes, the title
/// shown, and where it lands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetEntry {
    pub name: String,
    pub title: String,
    pub target: Target,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetError {
    Unknown { name: String, choices: Vec<String> },
    OtherHarness(String),
}

impl fmt::Display for TargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TargetError::Unknown { name, choices } => write!(
                f,
                "no account or agent named \"{name}\" — choose one of: {}",
                choices.join(", ")
            ),
            TargetError::OtherHarness(name) => write!(
                f,
                "account \"{name}\" is for a harness that cannot be handed to (Claude and Codex can)"
            ),
        }
    }
}

impl std::error::Error for TargetError {}

/// The harnesses a session can be handed to.
const HANDOFF_HARNESSES: [Harness; 2] = [Harness::Claude, Harness::Codex];

fn display_name(h: &Harness) -> &'static str {
    match h {
        Harness::Claude => "Claude",
        _ => "Codex",
    }
}

/// An account's name on the handoff's command line: `claude-devops`.
pub fn handle(account: &Account) -> String {
    format!("{}-{}", String::from(account.harness.clone()), account.id)
}

/// What `name` asks for from a pane running `current` under
/// `current_account`: nothing is a fresh session on the same login, a
/// harness name its default login, anything else an account by handle,
/// command, name or id, case-insensitively. Never a fallback to the default
/// login: landing on the wrong account is what accounts exist to prevent.
pub fn resolve_target(
    name: Option<&str>,
    current: &Harness,
    current_account: &str,
    accounts: &AccountList,
) -> Result<Target, TargetError> {
    let wanted = name.unwrap_or("").trim();
    if wanted.is_empty() {
        return Ok(Target {
            harness: current.clone(),
            account_id: current_account.to_owned(),
        });
    }
    let lowered = wanted.to_lowercase();
    if let Some(h) = HANDOFF_HARNESSES
        .iter()
        .find(|h| String::from((*h).clone()) == lowered)
    {
        return Ok(Target {
            harness: h.clone(),
            account_id: DEFAULT_ID.to_owned(),
        });
    }
    let found = accounts.0.iter().find(|a| {
        [handle(a), a.shim_name(), a.name.clone(), a.id.clone()]
            .into_iter()
            .any(|n| n.to_lowercase() == lowered)
    });
    let Some(account) = found else {
        return Err(TargetError::Unknown {
            name: wanted.to_owned(),
            choices: choice_names(accounts),
        });
    };
    if !HANDOFF_HARNESSES.contains(&account.harness) {
        return Err(TargetError::OtherHarness(account.name.clone()));
    }
    Ok(Target {
        harness: account.harness.clone(),
        account_id: account.id.clone(),
    })
}

fn choice_names(accounts: &AccountList) -> Vec<String> {
    HANDOFF_HARNESSES
        .iter()
        .map(|h| String::from(h.clone()))
        .chain(
            accounts
                .0
                .iter()
                .filter(|a| HANDOFF_HARNESSES.contains(&a.harness))
                .map(handle),
        )
        .collect()
}

/// Every target, in menu order: each harness's default login, then its
/// accounts by name.
pub fn targets(accounts: &AccountList) -> Vec<TargetEntry> {
    HANDOFF_HARNESSES
        .iter()
        .flat_map(|h| {
            let mut own: Vec<&Account> = accounts.0.iter().filter(|a| &a.harness == h).collect();
            own.sort_by_key(|a| a.name.to_lowercase());
            std::iter::once(TargetEntry {
                name: String::from(h.clone()),
                title: format!("{} · Default", display_name(h)),
                target: Target {
                    harness: h.clone(),
                    account_id: DEFAULT_ID.to_owned(),
                },
            })
            .chain(own.into_iter().map(move |a| TargetEntry {
                name: handle(a),
                title: format!("{} · {}", display_name(h), a.name),
                target: Target {
                    harness: h.clone(),
                    account_id: a.id.clone(),
                },
            }))
        })
        .collect()
}
