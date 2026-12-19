//! After a reboot: every pane of an awake project whose session is gone is
//! started again, its last screen replayed inside the new session.
//!
//! Only after a reboot. A session gone without one ended (its program
//! exited, or someone killed it), and a running session is never replaced.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use zetty_model::accounts::Account;
use zetty_model::agents::{resume_line, typeable};
use zetty_model::{Pane, Workspace};
use zetty_proto::local::socket_path;
use zetty_proto::{Frame, Msg};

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
/// is typed anyway.
pub const READY_WITHIN: Duration = Duration::from_secs(4);

pub fn recover(
    registry: &Registry,
    holder_exe: &std::path::Path,
    ws: &Workspace,
    accounts: &[Account],
    dirs: &StateDirs,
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
            if project.hibernated || registry.get(&pane.session).is_some() {
                continue;
            }
            let snap = snapshot_path(&dirs.snapshots, &pane.session);
            let replay = snap.exists().then_some(snap);
            match sessions::start(registry, holder_exe, pane_spec(pane, replay, accounts)) {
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
    let line = resume_line(&agent.harness, &agent.session, cwd, &set, &unset)?;
    typeable(&line).then_some(line)
}

/// Types a resume line into its pane once the shell has drawn (its screen
/// unchanged across two looks), or after `READY_WITHIN`. Nothing is typed
/// if a program other than the shell is in front by then.
pub fn type_resume(holders: &Path, resume: &Resume) -> io::Result<bool> {
    let ask = |msg| holder_call(holders, &resume.session, msg, Duration::from_secs(1));
    let deadline = Instant::now() + READY_WITHIN;
    let mut last: Option<String> = None;
    std::thread::sleep(Duration::from_millis(300));
    while Instant::now() < deadline {
        let screen = match ask(Msg::Capture { vt: false })? {
            Msg::Captured { text } => text,
            _ => String::new(),
        };
        if !screen.trim().is_empty() && last.as_ref() == Some(&screen) {
            break;
        }
        last = Some(screen);
        std::thread::sleep(Duration::from_millis(200));
    }
    if let Msg::InfoReply(info) = ask(Msg::Info)?
        && info.foreground.is_some()
    {
        return Ok(false);
    }
    let mut conn = Conn::connect_within(
        &socket_path(holders, &resume.session),
        "zettyd",
        Duration::from_secs(1),
    )?;
    conn.send(&Frame::Input(format!("{}\r", resume.line).into_bytes()))?;
    Ok(true)
}
