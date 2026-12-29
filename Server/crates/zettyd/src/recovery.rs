//! After a reboot: every pane of an awake project whose session is gone is
//! started again, its last screen replayed inside the new session.
//!
//! Only after a reboot. A session gone without one ended (its program
//! exited, or someone killed it), and a running session is never replaced.

use std::path::Path;
use std::time::{Duration, Instant};

use zetty_model::accounts::Account;
use zetty_model::agents::{start_line, typeable};
use zetty_model::{Pane, Workspace};
use zetty_proto::local::socket_path;
use zetty_proto::{Frame, Msg};

use crate::agents;
use crate::checkpoint::snapshot_path;
use crate::client::Conn;
use crate::durable;
use crate::registry::Registry;
use crate::registry::holder_call;
use crate::sessions;
use crate::state::{StateDirs, boot_id};
use crate::workspace::pane_spec;

/// What recovery did, for the log.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Recovered {
    pub rebooted: bool,
    pub started: usize,
    pub failed: usize,
    /// Agent conversations to resume in rebuilt panes, once their shells
    /// are ready (`type_resume`).
    pub resumes: Vec<Resume>,
}

/// A line to type into a rebuilt pane's shell.
#[derive(Debug, PartialEq, Eq)]
pub struct Resume {
    pub session: String,
    pub line: String,
}

/// How long a rebuilt shell gets to draw its prompt before the resume line
/// is typed anyway (if the shell is in front).
pub const READY_WITHIN: Duration = Duration::from_secs(4);

/// How long a resume waits for the shell to be in front before the pane is
/// left as a plain shell.
pub const RESUME_WITHIN: Duration = Duration::from_secs(10);

pub fn recover(
    registry: &Registry,
    holder_exe: &std::path::Path,
    ws: &Workspace,
    accounts: &[Account],
    dirs: &StateDirs,
    settings: &crate::project_settings::ProjectSettingsView,
) -> Recovered {
    // Neither failure below may stop the server from starting: every
    // running session would be out of reach.
    let now = match boot_id() {
        Ok(id) => id,
        Err(e) => {
            eprintln!("zettyd: cannot tell whether this is a new boot ({e}); rebuilding nothing");
            return Recovered::default();
        }
    };
    let last = std::fs::read_to_string(&dirs.boot).ok();
    let mut done = Recovered {
        rebooted: last.is_some_and(|l| l.trim() != now),
        ..Recovered::default()
    };
    if done.rebooted {
        for (project, _, pane) in ws.panes() {
            // A scratch pane is throwaway: never rebuilt.
            if project.hibernated || project.scratch || registry.get(&pane.session).is_some() {
                continue;
            }
            let snap = snapshot_path(&dirs.snapshots, &pane.session);
            let replay = snap.exists().then_some(snap);
            match sessions::start(
                registry,
                holder_exe,
                pane_spec(pane, &settings.env(project), replay, accounts),
            ) {
                Ok(_) => {
                    done.started += 1;
                    if let Some(line) = resume_for(pane, accounts) {
                        done.resumes.push(Resume {
                            session: pane.session.clone(),
                            line,
                        });
                    }
                }
                Err(e) => {
                    done.failed += 1;
                    eprintln!("zettyd: could not rebuild pane {}: {e}", pane.id);
                }
            }
        }
    }
    if let Err(e) = durable::write(&dirs.boot, now.as_bytes()) {
        eprintln!(
            "zettyd: could not save the boot id to {}: {e}",
            dirs.boot.display()
        );
    }
    done
}

/// The line that resumes a pane's agent, under the login it was running
/// with: the folder its hook reported, the default login for "" (the
/// variable unset, whatever the server's own environment holds), or, with
/// no report of it, the pane's account.
pub fn resume_for(pane: &Pane, accounts: &[Account]) -> Option<String> {
    line_for(pane, accounts, true)
}

/// `resume_for`, or (`resume` false) the line that starts the pane's
/// harness afresh under the same login.
pub fn line_for(pane: &Pane, accounts: &[Account], resume: bool) -> Option<String> {
    let agent = pane.agent.as_ref()?;
    let var = agent.harness.config_var();
    let (set, unset) = match (agent.config.as_deref(), var) {
        (Some(""), Some(v)) => (Vec::new(), vec![v.to_owned()]),
        (Some(dir), Some(v)) => (vec![(v.to_owned(), dir.to_owned())], Vec::new()),
        _ => (
            pane.account
                .as_ref()
                .and_then(|id| accounts.iter().find(|a| &a.id == id))
                .and_then(Account::env)
                .into_iter()
                .collect(),
            Vec::new(),
        ),
    };
    let cwd = agent.cwd.as_deref().unwrap_or(&pane.cwd);
    let session = resume.then_some(agent.session.as_str());
    let line = start_line(&agent.harness, session, cwd, &set, &unset)?;
    typeable(&line).then_some(line)
}

/// Ctrl-U, typed before a line into a shell: it clears whatever was
/// half-typed there (readline, zle and fish, and the tty's own line
/// discipline in a shell without an editor), so the line runs as it is.
pub const CLEAR_LINE: &str = "\u{15}";

/// Types a resume line into its pane once the shell has drawn: its screen
/// has changed from the replayed one and then held still, or
/// `READY_WITHIN` has passed. Then only while the shell is in front: a
/// startup program (an update prompt) would read the line itself. Err says
/// why the pane was left as a plain shell.
pub fn type_resume(holders: &Path, resume: &Resume) -> Result<(), String> {
    let ask = |msg| {
        holder_call(holders, &resume.session, msg, Duration::from_secs(1))
            .map_err(|e| e.to_string())
    };
    let capture = || match ask(Msg::Capture { vt: false })? {
        Msg::Captured { text } => Ok(text),
        other => Err(format!("unexpected answer {other:?}")),
    };
    let started = Instant::now();
    let baseline = capture()?;
    let mut last = baseline.clone();
    let mut drawn = false;
    while started.elapsed() < READY_WITHIN {
        std::thread::sleep(Duration::from_millis(200));
        let screen = capture()?;
        drawn |= screen != baseline;
        if drawn && screen == last {
            break;
        }
        last = screen;
    }
    loop {
        let front = match ask(Msg::Info)? {
            Msg::InfoReply(info) => agents::front(&info),
            _ => agents::Front::Unknown,
        };
        match front {
            agents::Front::Shell => break,
            _ if started.elapsed() > RESUME_WITHIN => {
                return Err(match front {
                    agents::Front::Program(Some(name)) => format!("{name} was in front"),
                    _ => "the shell never came to the front".into(),
                });
            }
            _ => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    let mut conn = Conn::to_holder(
        &socket_path(holders, &resume.session),
        "zettyd",
        Duration::from_secs(1),
    )
    .map_err(|e| e.to_string())?;
    conn.send(&Frame::Input(
        format!("{CLEAR_LINE}{}\r", resume.line).into_bytes(),
    ))
    .map_err(|e| e.to_string())
}
