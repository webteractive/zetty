//! Test doubles for the seams: a pane that plays back screens and keeps
//! what was typed, a clock that moves only when slept, and an events sink
//! that keeps what it was told.

use std::collections::VecDeque;
use std::io;
use std::sync::Mutex;
use std::time::Duration;

use crate::seams::{Clock, Event, Events, Pane};

/// Plays its screens back in order, repeating the last one; keeps every
/// key sent. A screen of `None` reads as an error (an unreadable pane).
pub struct ScriptedPane {
    screens: Mutex<VecDeque<Option<String>>>,
    last: Mutex<Option<String>>,
    sent: Mutex<Vec<Vec<u8>>>,
}

impl ScriptedPane {
    pub fn new(screens: Vec<&str>) -> ScriptedPane {
        ScriptedPane {
            screens: Mutex::new(screens.into_iter().map(|s| Some(s.to_owned())).collect()),
            last: Mutex::new(None),
            sent: Mutex::new(Vec::new()),
        }
    }

    /// Queues another screen.
    pub fn push_screen(&self, screen: &str) {
        self.screens
            .lock()
            .unwrap()
            .push_back(Some(screen.to_owned()));
    }

    /// Queues a read that fails.
    pub fn push_unreadable(&self) {
        self.screens.lock().unwrap().push_back(None);
    }

    /// Every key sent so far, one entry per `send`.
    pub fn sent(&self) -> Vec<Vec<u8>> {
        self.sent.lock().unwrap().clone()
    }
}

impl Pane for ScriptedPane {
    fn screen(&self) -> io::Result<String> {
        let next = self.screens.lock().unwrap().pop_front();
        match next {
            Some(Some(screen)) => {
                *self.last.lock().unwrap() = Some(screen.clone());
                Ok(screen)
            }
            Some(None) => Err(io::Error::other("unreadable")),
            None => self
                .last
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| io::Error::other("no screen")),
        }
    }

    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        self.sent.lock().unwrap().push(bytes.to_vec());
        Ok(())
    }
}

/// A clock that moves only when slept, and never blocks.
pub struct FakeClock {
    now: Mutex<f64>,
}

impl FakeClock {
    pub fn at(t: f64) -> FakeClock {
        FakeClock { now: Mutex::new(t) }
    }

    pub fn advance(&self, secs: f64) {
        *self.now.lock().unwrap() += secs;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> f64 {
        *self.now.lock().unwrap()
    }

    fn sleep(&self, d: Duration) {
        self.advance(d.as_secs_f64());
    }
}

/// Keeps every event emitted.
#[derive(Default)]
pub struct RecordingEvents {
    events: Mutex<Vec<Event>>,
}

impl RecordingEvents {
    pub fn taken(&self) -> Vec<Event> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

impl Events for RecordingEvents {
    fn emit(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }
}
