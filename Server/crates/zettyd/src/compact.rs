//! Has an agent compact its own conversation into a handoff, through its
//! pane: read the box, clear the way, type `/compact`, and wait for the
//! transcript to say it is done. The app's `ZmxRunner.submit` /
//! `.compact` and `HandoffCompactor.run`, with the same failure words
//! (`.hydra/rules/hibernation-handoffs.md`).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use zetty_model::agents::{AgentInfo, Harness};
use zetty_model::handoff::{
    PaneResult, compaction_line, has_compacted, has_reply, needs_compaction,
};
use zetty_model::prompt_box::{
    self, Readiness, box_is_empty, is_compacting, keys, readiness, says_nothing_to_compact,
    shows_compacted,
};
use zetty_proto::local::socket_path;
use zetty_proto::{Frame, Msg};

use crate::client::Conn;
use crate::registry::holder_call;
use crate::transcripts;

/// How much of a transcript is read to judge it, from either end.
const TRANSCRIPT_READ: u64 = 4 << 20;
/// How much of a pane's history is read for its box.
const SCREEN_READ: usize = 64 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// The whole compaction.
    pub deadline: Duration,
    /// Between reads of the transcript.
    pub poll: Duration,
    /// Between reads of the screen while waiting.
    pub screen: Duration,
    /// Screens at rest in a row that mean it did not compact.
    pub resting_reads: u32,
    /// After each key, before the screen is read again.
    pub settle: Duration,
    /// Between the text and its Enter.
    pub enter_delay: Duration,
}

impl Timing {
    pub const APP: Timing = Timing {
        deadline: Duration::from_secs(300),
        poll: Duration::from_secs(1),
        screen: Duration::from_secs(5),
        resting_reads: 3,
        settle: Duration::from_millis(1500),
        enter_delay: Duration::from_millis(300),
    };
}

/// A pane to read and type into.
pub trait Pane {
    /// The screen and recent history, styles included.
    fn screen(&self) -> io::Result<String>;
    fn send(&self, bytes: &[u8]) -> io::Result<()>;
}

/// A pane's session, through its holder.
pub struct HolderPane {
    pub holders: PathBuf,
    pub session: String,
}

const HOLDER_TIMEOUT: Duration = Duration::from_secs(2);

impl Pane for HolderPane {
    fn screen(&self) -> io::Result<String> {
        match holder_call(
            &self.holders,
            &self.session,
            Msg::Capture { vt: true },
            HOLDER_TIMEOUT,
        )? {
            Msg::Captured { text } => Ok(prompt_box::tail(text.as_bytes(), SCREEN_READ)),
            other => Err(io::Error::other(format!("unexpected answer {other:?}"))),
        }
    }

    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        let mut conn = Conn::to_holder(
            &socket_path(&self.holders, &self.session),
            "zettyd",
            HOLDER_TIMEOUT,
        )?;
        conn.send(&Frame::Input(bytes.to_vec()))
    }
}

const DRAFT: &str = "its prompt box holds a draft or a question";

/// Types `line` into the agent's box and submits it, never over a draft or
/// a question. A turn running (`mid_turn`, or Codex showing one) is stopped
/// first, and only once the box was seen empty: what appears in it after
/// the interrupt came from the interrupt.
pub fn submit(
    pane: &dyn Pane,
    line: &str,
    harness: &Harness,
    mid_turn: bool,
    t: &Timing,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    const UNREADABLE: &str = "its screen could not be read";
    let read = || pane.screen().map_err(|_| UNREADABLE.to_owned());
    let stop = || {
        if cancelled.load(Ordering::SeqCst) {
            Err("cancelled".to_owned())
        } else {
            Ok(())
        }
    };
    // Each key only while the attempt stands: a cancel never interrupts. A
    // key that cannot be sent fails the attempt, in the app's words.
    let key = |k: &[u8]| {
        stop()?;
        pane.send(k).map_err(|_| UNREADABLE.to_owned())?;
        std::thread::sleep(t.settle);
        Ok::<(), String>(())
    };
    stop()?;
    let screen = read()?;
    if !box_is_empty(&screen, harness) {
        return Err(DRAFT.into());
    }
    let mut state = readiness(&screen, harness);
    if mid_turn || state == Readiness::Working {
        key(keys::ESCAPE)?;
        state = readiness(&read()?, harness);
        if state == Readiness::Working {
            key(keys::BARE_ESCAPE)?;
            state = readiness(&read()?, harness);
        }
        if state == Readiness::Blocked {
            key(keys::CTRL_C)?;
            state = readiness(&read()?, harness);
        }
        if state != Readiness::Ready {
            return Err("its turn could not be stopped".into());
        }
    }
    if state != Readiness::Ready {
        return Err(DRAFT.into());
    }
    stop()?;
    pane.send(line.as_bytes())
        .map_err(|_| "the request could not be typed".to_owned())?;
    std::thread::sleep(t.enter_delay);
    pane.send(b"\r")
        .map_err(|_| "the request could not be submitted".to_owned())?;
    std::thread::sleep(t.settle);
    // An unreadable screen here counts as submitted.
    if pane.screen().is_ok_and(|s| !box_is_empty(&s, harness)) {
        // Submitted already: the Enter retry and its Ctrl+C clean-up go
        // ahead even after a cancel, as the app's do.
        pane.send(keys::ENTER).map_err(|_| UNREADABLE.to_owned())?;
        std::thread::sleep(t.settle);
        if pane.screen().is_ok_and(|s| !box_is_empty(&s, harness)) {
            let _ = pane.send(keys::CTRL_C);
            return Err("the request sat in its prompt box unsent".into());
        }
    }
    Ok(())
}

/// The transcript, if the agent has said anything in it: a cleared or
/// brand-new chat, or none at all, has nothing to hand off.
fn conversation(home: &Path, agent: &AgentInfo) -> Option<PathBuf> {
    let path = transcripts::find(home, agent)?;
    let head = transcripts::read_head(&path, TRANSCRIPT_READ).ok()?;
    (head.len() as u64 >= TRANSCRIPT_READ || has_reply(&agent.harness, &head)).then_some(path)
}

/// Where a pane's conversation stands before a hibernate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handoff {
    /// No conversation, or nothing in it to hand off.
    Nothing,
    /// Compacted already, with nothing said since: a handoff as it is.
    Ready,
    /// Still to compact.
    Needed,
}

pub fn handoff(home: &Path, agent: &AgentInfo) -> Handoff {
    let Some(path) = conversation(home, agent) else {
        return Handoff::Nothing;
    };
    match transcripts::read_tail(&path, TRANSCRIPT_READ) {
        Ok(tail) if !needs_compaction(&agent.harness, &tail) => Handoff::Ready,
        // Unreadable now: let the job try, and fail with its reason.
        _ => Handoff::Needed,
    }
}

/// Whether the pane's agent has a conversation still to compact: `false`
/// for one with nothing to hand off, or compacted already.
pub fn needs_handoff(home: &Path, agent: &AgentInfo) -> bool {
    handoff(home, agent) == Handoff::Needed
}

/// One pane's handoff: skipped with nothing to hand off, compacted already
/// with nothing new since, otherwise asked for and waited on. Done is read
/// from transcript lines written after the request; the screen only says
/// when the agent stopped without compacting.
pub fn compact(
    pane: &dyn Pane,
    home: &Path,
    agent: &AgentInfo,
    mid_turn: bool,
    t: &Timing,
    cancelled: &AtomicBool,
) -> PaneResult {
    let Some(path) = conversation(home, agent) else {
        return PaneResult::Skipped;
    };
    match transcripts::read_tail(&path, TRANSCRIPT_READ) {
        Ok(tail) if !needs_compaction(&agent.harness, &tail) => return PaneResult::Compacted,
        Ok(_) => {}
        Err(e) => return PaneResult::Failed(format!("its transcript could not be read: {e}")),
    }
    let Some(line) = compaction_line(&agent.harness) else {
        return PaneResult::Skipped;
    };
    // Read from where it ends now: from 0 would load the whole transcript
    // each poll and take an old compaction's marker for this one.
    let mut offset = match std::fs::metadata(&path) {
        Ok(m) => m.len(),
        Err(e) => return PaneResult::Failed(format!("its transcript could not be read: {e}")),
    };
    let started = Instant::now();
    if let Err(reason) = submit(pane, &line, &agent.harness, mid_turn, t, cancelled) {
        return PaneResult::Failed(reason);
    }
    let mut next_screen = Instant::now() + t.screen;
    let mut resting = 0;
    // Asked for: the agent compacts whatever happens to this attempt, so
    // the job watches to the end (a cancel only drops its answer), and
    // while it does, its pane is not asked again.
    while started.elapsed() < t.deadline {
        std::thread::sleep(t.poll);
        if let Ok((appended, at)) = transcripts::read_from(&path, offset) {
            offset = at;
            if has_compacted(&agent.harness, &appended) {
                return PaneResult::Compacted;
            }
        }
        if Instant::now() < next_screen {
            continue;
        }
        next_screen = Instant::now() + t.screen;
        let Ok(screen) = pane.screen() else {
            resting = 0;
            continue;
        };
        let at_rest = !is_compacting(&screen)
            && !shows_compacted(&screen)
            && readiness(&screen, &agent.harness) == Readiness::Ready;
        if !at_rest {
            resting = 0;
            continue;
        }
        if says_nothing_to_compact(&screen) {
            return PaneResult::Compacted;
        }
        resting += 1;
        if resting >= t.resting_reads {
            return PaneResult::Failed("it did not compact".into());
        }
    }
    PaneResult::Failed("compacting took over 5 minutes".into())
}

/// Where the pane's transcript ends now, for `await_own`: measured before
/// the pane is told to compact, so a quick compaction is not missed.
pub fn transcript_end(home: &Path, agent: &AgentInfo) -> Option<u64> {
    let path = conversation(home, agent)?;
    std::fs::metadata(path).map(|m| m.len()).ok()
}

/// The pane that asked for its own project's hibernate compacts itself (the
/// mod types `/compact`); its screen is never read and nothing is typed.
/// `from` is `transcript_end` from before it was told to; none (its end
/// could not be read) fails rather than read the transcript from its start.
pub fn await_own(
    home: &Path,
    agent: &AgentInfo,
    from: Option<u64>,
    t: &Timing,
    cancelled: &AtomicBool,
) -> PaneResult {
    let Some(path) = conversation(home, agent) else {
        return PaneResult::Skipped;
    };
    let Some(mut offset) = from else {
        return PaneResult::Failed("its transcript could not be read".into());
    };
    let started = Instant::now();
    while started.elapsed() < t.deadline {
        if cancelled.load(Ordering::SeqCst) {
            return PaneResult::Failed("cancelled".into());
        }
        std::thread::sleep(t.poll);
        if let Ok((appended, at)) = transcripts::read_from(&path, offset) {
            offset = at;
            if has_compacted(&agent.harness, &appended) {
                return PaneResult::Compacted;
            }
        }
    }
    PaneResult::Failed("it did not compact itself within 5 minutes".into())
}
