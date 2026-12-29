//! What the core needs from the host it runs in: a pane to read and type
//! into, a clock, and somewhere to say what happened. zettyd implements
//! them over holders, the app over zmx (through `zetty-client`'s callbacks).

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use zetty_model::agents::{AgentState, PaneAgent};

use crate::accounts::AccountList;
use crate::foreground::PaneForeground;
use crate::relaunch::Finish;

/// A pane to read and type into.
pub trait Pane: Send + Sync {
    /// The screen and recent history, styles included (the last 64 KiB).
    fn screen(&self) -> io::Result<String>;
    fn send(&self, bytes: &[u8]) -> io::Result<()>;
    /// What has the pane's terminal; `Unknown` when it cannot be read.
    fn foreground(&self) -> PaneForeground;
    /// Whether the program in front has work of its own still running.
    fn detached_work(&self) -> bool;
}

/// Time, so the flows' waits can be run instantly in tests.
pub trait Clock: Send + Sync {
    /// Seconds since 1970.
    fn now(&self) -> f64;
    fn sleep(&self, d: Duration);
}

/// Where the core says what happened: zettyd pushes it to subscribers, the
/// app gets it through its event callback.
pub trait Events: Send + Sync {
    fn emit(&self, event: Event);
}

/// Something the core reports while a flow runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// A job took a pane over: it is covered until the job finishes.
    JobStarted { pane: String, job: JobKind },
    /// How it ended; `message` says why when it did not go well.
    JobFinished {
        pane: String,
        job: JobKind,
        finish: Finish,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// A pane's agent status moved (the app's board, through the bridge):
    /// `state` None is no agent.
    AgentStatus {
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous: Option<AgentState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<AgentState>,
        /// Post "needs you" now.
        #[serde(default)]
        raised_attention: bool,
        /// Post the finished-turn banner now.
        #[serde(default)]
        finished: bool,
        /// The pane's agent as the board now shows it; none once it is gone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<PaneAgent>,
    },
    /// A hibernate the bridge ran is over: `put_away` (its records are
    /// saved; the host tears the panes down), `left_awake` (`pane` could
    /// not hand off, `reason` says why) or `cancelled`.
    HibernationFinished {
        project: String,
        outcome: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

/// A job that relaunches a pane's agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Restart,
    Handoff,
}

/// What every flow is run with: the host's clock and events, the home the
/// harness stores live under, the logins, and how a process is signalled.
#[derive(Clone)]
pub struct CoreCtx {
    pub clock: Arc<dyn Clock>,
    pub events: Arc<dyn Events>,
    pub home: PathBuf,
    pub accounts: AccountList,
    /// SIGTERM to a pid; false when it could not be sent.
    pub kill: Arc<dyn Fn(i32) -> bool + Send + Sync>,
}

/// The real clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}
