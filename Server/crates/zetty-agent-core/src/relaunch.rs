//! Quitting a pane's agent and bringing one back: the app's
//! `AgentRelaunch` (decisions, tick by tick), `CodexBoxClearer`, and the
//! loop `AgentRestartJob` runs, with `ZmxRunner.typeCodexQuit`, `sendLine`
//! and `pressEnterKey`. Every wait goes through `Clock::sleep`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zetty_model::agents::{Harness, harness_from_name};
use zetty_model::prompt_box::{
    box_holds, box_is_empty, codex_composer, is_codex_composer_blank, is_codex_working, keys,
    shows_input,
};

use crate::foreground::PaneForeground;
use crate::lines::typed;
use crate::seams::{Clock, Pane};

/// How a harness is made to quit, keeping its conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quit {
    /// SIGTERM to the agent's own process: Claude shuts down as on `/exit`,
    /// whatever its box holds.
    Terminate,
    /// This line, typed into an input box cleared first, then Enter: Codex
    /// dies on a signal with its terminal modes still on.
    Typed(&'static str),
}

/// The way out per harness, or `None`: a refusal, never a guess.
pub fn quit_for(h: &Harness) -> Option<Quit> {
    match h {
        Harness::Claude => Some(Quit::Terminate),
        Harness::Codex => Some(Quit::Typed("/quit")),
        Harness::Other(_) => None,
    }
}

/// The budgets of a relaunch (the app's defaults).
#[derive(Clone, Debug, PartialEq)]
pub struct RelaunchTiming {
    pub poll: Duration,
    /// Seconds for the old agent to go.
    pub quit_within: f64,
    /// Seconds, from the line being typed, for the new one to come up.
    pub return_within: f64,
    /// Ticks in a row the new agent must be seen before it counts as up.
    pub ready_sightings: u32,
    /// Seconds before a typed quit's Enter is pressed again.
    pub enter_retry_after: f64,
}

impl Default for RelaunchTiming {
    fn default() -> RelaunchTiming {
        RelaunchTiming {
            poll: Duration::from_millis(500),
            quit_within: 30.0,
            return_within: 60.0,
            ready_sightings: 5,
            enter_retry_after: 3.0,
        }
    }
}

/// How a relaunch ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Finish {
    Back,
    /// Nothing was sent after the quit: the old agent never went.
    DidNotQuit,
    /// The line was sent but the new agent never came up.
    DidNotComeBack,
    /// Codex's composer could not be cleared for its quit line, or its
    /// screen read. Nothing was typed.
    CouldNotQuit,
    /// The box held a draft or a question and the caller asked to keep it.
    /// Nothing was sent.
    KeptInput,
    /// No line to come back with. Nothing was sent.
    NoLine,
    /// Stopped from outside before it ended.
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Wait,
    /// SIGTERM to this process (the agent's own).
    Terminate(i32),
    /// Clear the box and type the quit line.
    TypeQuit,
    /// Press Enter once if the quit line still sits in the box: one typed
    /// with its Enter can be read as a paste. Never pressed blind.
    RetryQuitEnter,
    /// Type the resume (or launch) line into the shell.
    SendLine,
    Finish(Finish),
}

enum Phase {
    Quitting,
    Returning { deadline: f64, sightings: u32 },
    Done,
}

/// One relaunch, as decisions made tick by tick from what has the pane's
/// terminal. The line is sent only once the shell is positively back in
/// front; the new agent must be seen `ready_sightings` ticks in a row and
/// have drawn its input (or reached the deadline). Each phase has its own
/// budget.
pub struct AgentRelaunch {
    old: Harness,
    returning: Harness,
    quit: Quit,
    quit_deadline: f64,
    return_within: f64,
    ready_sightings: u32,
    enter_retry_after: f64,
    phase: Phase,
    quit_sent_at: Option<f64>,
    enter_retried: bool,
}

fn is(front_name: &str, h: &Harness) -> bool {
    harness_from_name(front_name).as_ref() == Some(h)
}

impl AgentRelaunch {
    pub fn new(
        old: Harness,
        returning: Harness,
        quit: Quit,
        start: f64,
        t: &RelaunchTiming,
    ) -> AgentRelaunch {
        AgentRelaunch {
            old,
            returning,
            quit,
            quit_deadline: start + t.quit_within,
            return_within: t.return_within,
            ready_sightings: t.ready_sightings,
            enter_retry_after: t.enter_retry_after,
            phase: Phase::Quitting,
            quit_sent_at: None,
            enter_retried: false,
        }
    }

    /// The next thing to do. `input_drawn` reads the screen, so it is asked
    /// only once the new agent has been up long enough to matter.
    pub fn step(
        &mut self,
        front: &PaneForeground,
        now: f64,
        input_drawn: &dyn Fn() -> bool,
    ) -> Step {
        match self.phase {
            Phase::Done => Step::Wait,
            Phase::Quitting => {
                if *front == PaneForeground::Shell {
                    self.phase = Phase::Returning {
                        deadline: now + self.return_within,
                        sightings: 0,
                    };
                    return Step::SendLine;
                }
                if let PaneForeground::Tool { name, pid } = front
                    && is(name, &self.old)
                {
                    let Some(sent_at) = self.quit_sent_at else {
                        self.quit_sent_at = Some(now);
                        return match self.quit {
                            Quit::Terminate => Step::Terminate(*pid),
                            Quit::Typed(_) => Step::TypeQuit,
                        };
                    };
                    if matches!(self.quit, Quit::Typed(_))
                        && !self.enter_retried
                        && now >= sent_at + self.enter_retry_after
                    {
                        self.enter_retried = true;
                        return Step::RetryQuitEnter;
                    }
                }
                if now >= self.quit_deadline {
                    self.finish(Finish::DidNotQuit)
                } else {
                    Step::Wait
                }
            }
            Phase::Returning {
                deadline,
                sightings,
            } => {
                let up =
                    matches!(front, PaneForeground::Tool { name, .. } if is(name, &self.returning));
                if !up {
                    // Not up, or it vanished mid-settle: count over.
                    self.phase = Phase::Returning {
                        deadline,
                        sightings: 0,
                    };
                    return if now >= deadline {
                        self.finish(Finish::DidNotComeBack)
                    } else {
                        Step::Wait
                    };
                }
                let seen = sightings + 1;
                self.phase = Phase::Returning {
                    deadline,
                    sightings: seen,
                };
                if seen >= self.ready_sightings && (now >= deadline || input_drawn()) {
                    self.finish(Finish::Back)
                } else {
                    Step::Wait
                }
            }
        }
    }

    fn finish(&mut self, f: Finish) -> Step {
        self.phase = Phase::Done;
        Step::Finish(f)
    }
}

/// What to press in a Codex pane so `/quit` lands in an empty composer:
/// typed after a draft it was submitted with it, typed into a question it
/// answered it. Each call reads one screen and names one key.
#[derive(Default)]
pub struct CodexBoxClearer {
    /// The composer as the last clear left it, to see whether it did anything.
    after_clear: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearKey {
    /// Escape: a turn is running.
    Interrupt,
    /// Escape: something Ctrl-U cannot clear (a menu row), or no composer.
    Dismiss,
    /// Ctrl-U: the composer holds text, one line a press.
    ClearLine,
    /// The composer is empty and Codex is at rest.
    TypeQuit,
}

impl CodexBoxClearer {
    pub fn next(&mut self, vt: &str) -> ClearKey {
        if is_codex_working(vt) {
            return ClearKey::Interrupt;
        }
        let Some(composer) = codex_composer(vt) else {
            return ClearKey::Dismiss;
        };
        if is_codex_composer_blank(vt) {
            return ClearKey::TypeQuit;
        }
        // A clear that changed nothing met a menu row, not text.
        if self.after_clear.as_deref() == Some(composer.as_str()) {
            self.after_clear = None;
            return ClearKey::Dismiss;
        }
        self.after_clear = Some(composer);
        ClearKey::ClearLine
    }
}

/// Ctrl-U presses and screen reads a Codex quit may spend, and how many of
/// them may be Escape.
const CODEX_CLEAR_PRESSES: u32 = 60;
const CODEX_CLEAR_ESCAPES: u32 = 4;
/// The gap between a line and its Enter: together they read as a paste.
pub const ENTER_DELAY: Duration = Duration::from_millis(300);
/// How long a harness is given to act on a key before it is looked at again.
const INTERRUPT_SETTLE: Duration = Duration::from_millis(1500);

/// Types `line`, then Enter in a write of its own. False when either write
/// failed.
pub fn send_line(pane: &dyn Pane, clock: &dyn Clock, line: &str) -> bool {
    if pane.send(line.as_bytes()).is_err() {
        return false;
    }
    clock.sleep(ENTER_DELAY);
    pane.send(b"\r").is_ok()
}

/// Types `line` (Codex's `/quit`) into a composer cleared first, the screen
/// read before every key. False, with nothing more typed, when the screen
/// cannot be read or the composer will not clear.
pub fn type_codex_quit(pane: &dyn Pane, clock: &dyn Clock, line: &str) -> bool {
    let mut clearer = CodexBoxClearer::default();
    let mut escapes = 0;
    for _ in 0..CODEX_CLEAR_PRESSES {
        let Ok(screen) = pane.screen() else {
            return false;
        };
        match clearer.next(&screen) {
            ClearKey::TypeQuit => return send_line(pane, clock, line),
            ClearKey::Interrupt | ClearKey::Dismiss => {
                if escapes >= CODEX_CLEAR_ESCAPES {
                    return false;
                }
                // The bare byte every other try, for a Codex with the
                // keyboard protocol off.
                let key = if escapes % 2 == 0 {
                    keys::ESCAPE
                } else {
                    keys::BARE_ESCAPE
                };
                escapes += 1;
                if pane.send(key).is_err() {
                    return false;
                }
                clock.sleep(INTERRUPT_SETTLE);
            }
            ClearKey::ClearLine => {
                if pane.send(b"\x15").is_err() {
                    return false;
                }
                clock.sleep(ENTER_DELAY);
            }
        }
    }
    false
}

/// One relaunch to run: the pane, the way back, and what may stop it.
pub struct RelaunchJob<'a> {
    pub pane: &'a dyn Pane,
    pub clock: &'a dyn Clock,
    pub old: Harness,
    pub returning: Harness,
    /// The resume (or launch) line, or `find_line` looks it up first. With
    /// neither, the job only quits the agent: it ends `Back` once the shell
    /// is in front (a brief-only handoff).
    pub line: Option<String>,
    pub find_line: Option<Box<dyn FnOnce() -> Option<String> + Send + 'a>>,
    /// The word the new agent's input is looked for below.
    pub marker: String,
    /// Refuse, sending nothing, when the box holds a draft or a question.
    pub keeping_input: bool,
    pub cancelled: &'a AtomicBool,
    /// SIGTERM to a pid; false when it could not be sent.
    pub kill: &'a dyn Fn(i32) -> bool,
}

/// Runs a relaunch to its end (`AgentRestartJob.tick`, looped). Blocking.
pub fn run_relaunch(job: RelaunchJob, t: &RelaunchTiming) -> Finish {
    let pane = job.pane;
    // The way back is settled before the way out is taken.
    let line = match (job.line, job.find_line) {
        (Some(l), _) => Some(l),
        (None, Some(find)) => match find() {
            Some(l) => Some(l),
            None => return Finish::NoLine,
        },
        (None, None) => None,
    };
    if job.keeping_input
        && let Ok(screen) = pane.screen()
        && !box_is_empty(&screen, &job.old)
    {
        return Finish::KeptInput;
    }
    let Some(quit) = quit_for(&job.old) else {
        return Finish::CouldNotQuit;
    };
    let mut relaunch = AgentRelaunch::new(
        job.old.clone(),
        job.returning.clone(),
        quit,
        job.clock.now(),
        t,
    );
    let marker = (!job.marker.is_empty()).then_some(job.marker.as_str());
    let input_drawn = || {
        pane.screen()
            .is_ok_and(|s| shows_input(&s, &job.returning, marker))
    };
    loop {
        if job.cancelled.load(Ordering::SeqCst) {
            return Finish::Cancelled;
        }
        match relaunch.step(&pane.foreground(), job.clock.now(), &input_drawn) {
            Step::Wait => {}
            Step::Terminate(pid) => {
                // Gone already, most likely, if it fails: the next reading says.
                (job.kill)(pid);
            }
            Step::TypeQuit => {
                let Quit::Typed(text) = quit else {
                    return Finish::CouldNotQuit;
                };
                let ok = if job.old == Harness::Codex {
                    type_codex_quit(pane, job.clock, text)
                } else {
                    send_line(pane, job.clock, text)
                };
                if !ok {
                    return Finish::CouldNotQuit;
                }
            }
            Step::RetryQuitEnter => {
                if let Quit::Typed(text) = quit
                    && pane.screen().is_ok_and(|s| box_holds(&s, &job.old, text))
                {
                    let _ = pane.send(keys::ENTER);
                }
            }
            Step::SendLine => match &line {
                Some(line) => {
                    let _ = pane.send(&typed(line));
                }
                None => return Finish::Back,
            },
            Step::Finish(f) => return f,
        }
        job.clock.sleep(t.poll);
    }
}
