//! What the core needs from the host it runs in: a pane to read and type
//! into, a clock, and somewhere to say what happened. zettyd implements
//! them over holders, the app over zmx (through `zetty-client`'s callbacks).

use std::io;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::foreground::PaneForeground;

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
pub enum Event {}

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
