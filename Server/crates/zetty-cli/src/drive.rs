//! Typing into and reading panes, named the way `zetty` names them.

use std::time::{Duration, Instant};

use zetty_model::{Workspace, keys};
use zetty_proto::{Frame, Msg};
use zettyd::client::Conn;

use crate::client::{self, CliError, EXIT_ERROR, request, unexpected};
use crate::panes::{self, PaneRef};

/// `--pane` / `--cwd`, or by default the pane this runs in.
#[derive(clap::Args, Debug, Clone)]
pub struct PaneArgs {
    /// The pane: a prefix of its 8-hex id from `status`
    #[arg(long)]
    pub pane: Option<String>,
    /// The pane whose folder is this path
    #[arg(long, conflicts_with = "pane")]
    pub cwd: Option<String>,
}

/// How long a woken pane may take to have its session again.
const WAKE_WAIT: Duration = Duration::from_secs(10);
/// How long a woken agent pane may take to have its agent in front again:
/// the server types the resume line once the shell has drawn (up to 4 s)
/// and gives up after 10.
const AGENT_WAIT: Duration = Duration::from_secs(15);
/// How long a woken pane's screen may take to draw and settle before text
/// is typed anyway: the app's `resumeGracePeriod`.
const SETTLE_WITHIN: Duration = Duration::from_secs(4);
/// The pause between the writes of one `send`: arriving together, text and
/// keys are read as one paste, and the Enter kept as a newline.
const KEY_GAP: Duration = Duration::from_millis(50);
/// Before the Enter: the app's `enterDelay`, which Codex needs.
const ENTER_GAP: Duration = Duration::from_millis(300);

pub fn workspace(sup: &mut Conn) -> Result<Workspace, CliError> {
    match request(sup, Msg::GetWorkspace)? {
        Msg::WorkspaceState { workspace } => serde_json::from_value(workspace).map_err(|e| {
            CliError::new(
                EXIT_ERROR,
                format!("the server sent a workspace this zetty-rs cannot read: {e}"),
            )
        }),
        other => Err(unexpected(&other)),
    }
}

/// The pane `args` names on the target server.
pub fn find(sup: &mut Conn, args: &PaneArgs) -> Result<PaneRef, CliError> {
    let here = client::is_local()
        .then(|| std::env::var("ZETTY_PANE").ok())
        .flatten();
    panes::resolve(
        &workspace(sup)?,
        args.pane.as_deref(),
        args.cwd.as_deref(),
        here.as_deref(),
    )
}

/// Wakes the pane's project when it is hibernated, as `wake` does (its
/// agents resume), and waits until the pane can take input: its agent back
/// in front, and its screen drawn.
fn wake(sup: &mut Conn, pane: &PaneRef) -> Result<(), CliError> {
    if !pane.hibernated {
        return Ok(());
    }
    let req = Msg::Wake {
        project: pane.project_id.clone(),
        mode: "resume".into(),
    };
    match request(sup, req)? {
        Msg::Woke { .. } => {}
        other => return Err(unexpected(&other)),
    }
    started(sup, pane)?;
    if pane.agent {
        agent_in_front(pane)?;
    }
    settle(&pane.session);
    Ok(())
}

/// Waits for the pane's session to be listed again.
fn started(sup: &mut Conn, pane: &PaneRef) -> Result<(), CliError> {
    let deadline = Instant::now() + WAKE_WAIT;
    loop {
        match request(sup, Msg::List)? {
            Msg::Sessions { sessions } if sessions.iter().any(|s| s.name == pane.session) => {
                return Ok(());
            }
            Msg::Sessions { .. } => {}
            other => return Err(unexpected(&other)),
        }
        if Instant::now() > deadline {
            return Err(CliError::new(
                EXIT_ERROR,
                format!(
                    "woke {} but pane {} did not start within {} s",
                    pane.project,
                    pane.short,
                    WAKE_WAIT.as_secs()
                ),
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn holder_ask(session: &str, msg: Msg) -> Option<Msg> {
    client::holder(session).ok()?.request(msg).ok()
}

/// Waits for a program other than the shell to be in front of the pane:
/// the agent the server resumed. Typing before then would hand the text to
/// the shell.
fn agent_in_front(pane: &PaneRef) -> Result<(), CliError> {
    let deadline = Instant::now() + AGENT_WAIT;
    while Instant::now() < deadline {
        if let Some(Msg::InfoReply(info)) = holder_ask(&pane.session, Msg::Info)
            && matches!(
                zettyd::agents::front(&info),
                zettyd::agents::Front::Program(_)
            )
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(CliError::new(
        EXIT_ERROR,
        format!(
            "woke {}, but the agent in pane {} did not start within {} s; nothing was sent",
            pane.project,
            pane.short,
            AGENT_WAIT.as_secs()
        ),
    ))
}

/// Waits, up to `SETTLE_WITHIN`, for the program just brought to the front
/// to draw (the screen changes from how it was when it came to the front)
/// and then hold still: until it has drawn it is not reading its input yet,
/// and a screen that is merely still says nothing of a program slow to
/// start.
fn settle(session: &str) {
    let capture = || match holder_ask(session, Msg::Capture { vt: false }) {
        Some(Msg::Captured { text }) => Some(text),
        _ => None,
    };
    let deadline = Instant::now() + SETTLE_WITHIN;
    let before = capture();
    let mut last = before.clone();
    let mut drawn = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        let now = capture();
        if drawn && now == last {
            return;
        }
        drawn |= now.is_some() && now != before;
        last = now;
    }
}

/// `send`: the text (words joined by spaces), then each key, then Enter,
/// each a write of its own. Keys are checked before anything is woken or typed.
pub fn send(
    args: &PaneArgs,
    text: &[String],
    key_names: &[String],
    enter: bool,
) -> Result<(), CliError> {
    let mut writes: Vec<(Duration, Vec<u8>)> = Vec::new();
    if !text.is_empty() {
        writes.push((Duration::ZERO, text.join(" ").into_bytes()));
    }
    for name in key_names {
        let bytes = keys::encode(name)
            .ok_or_else(|| CliError::new(EXIT_ERROR, format!("unknown key {name:?}")))?;
        writes.push((KEY_GAP, bytes));
    }
    if enter {
        writes.push((ENTER_GAP, b"\r".to_vec()));
    }
    if writes.is_empty() {
        return Err(CliError::new(
            EXIT_ERROR,
            "nothing to send: pass text, --key or --enter",
        ));
    }
    let mut sup = client::supervisor()?;
    let pane = find(&mut sup, args)?;
    pane.reachable()?;
    wake(&mut sup, &pane)?;
    let mut holder = client::holder(&pane.session)?;
    for (i, (gap, bytes)) in writes.into_iter().enumerate() {
        if i > 0 {
            std::thread::sleep(gap);
        }
        holder.send(&Frame::Input(bytes))?;
    }
    Ok(())
}

/// `capture`: the pane's scrollback and screen, or its last `lines`.
pub fn capture(args: &PaneArgs, lines: Option<usize>) -> Result<String, CliError> {
    let mut sup = client::supervisor()?;
    let pane = find(&mut sup, args)?;
    pane.reachable()?;
    if pane.hibernated {
        return Err(CliError::new(
            EXIT_ERROR,
            format!(
                "{} is hibernated: pane {} has no screen until it wakes",
                pane.project, pane.short
            ),
        ));
    }
    let msg = Msg::To {
        name: pane.session,
        msg: Box::new(Msg::Capture { vt: false }),
    };
    let text = match request(&mut sup, msg)? {
        Msg::Captured { text } => text,
        other => return Err(unexpected(&other)),
    };
    Ok(match lines {
        None => text,
        Some(n) => {
            let all: Vec<&str> = text.trim_end_matches('\n').split('\n').collect();
            all[all.len().saturating_sub(n)..].join("\n") + "\n"
        }
    })
}
