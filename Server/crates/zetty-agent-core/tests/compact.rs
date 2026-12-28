//! Having an agent compact its conversation through its pane: the app's
//! `ZmxRunner.submit` and `.compact`, against a scripted pane that draws a
//! Claude or Codex box and writes the transcript the way the harness does.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use zetty_agent_core::compact::{Pane, Timing, await_own, compact, submit, transcript_end};
use zetty_model::agents::{AgentInfo, Harness};
use zetty_model::handoff::PaneResult;
use zetty_model::prompt_box::keys;

const TIMING: Timing = Timing {
    deadline: Duration::from_secs(5),
    poll: Duration::from_millis(20),
    screen: Duration::from_millis(40),
    resting_reads: 3,
    settle: Duration::from_millis(20),
    enter_delay: Duration::from_millis(10),
};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Compacts when the line is submitted.
    Compacts,
    /// Takes the line and does nothing with it.
    Ignores,
    /// A draft sits in the box.
    Draft,
    /// Mid-turn: Codex says so; Escape stops it.
    Working,
}

struct FakeAgent {
    harness: Harness,
    mode: Mutex<Mode>,
    transcript: PathBuf,
    /// Everything typed, in order.
    sent: Mutex<Vec<Vec<u8>>>,
    typed: Mutex<String>,
}

impl FakeAgent {
    fn new(harness: Harness, mode: Mode, transcript: &Path) -> FakeAgent {
        FakeAgent {
            harness,
            mode: Mutex::new(mode),
            transcript: transcript.to_owned(),
            sent: Mutex::new(Vec::new()),
            typed: Mutex::new(String::new()),
        }
    }

    fn sent(&self) -> Vec<Vec<u8>> {
        self.sent.lock().unwrap().clone()
    }
}

impl Pane for FakeAgent {
    fn screen(&self) -> std::io::Result<String> {
        let rule = "─".repeat(30);
        let mode = *self.mode.lock().unwrap();
        let typed = self.typed.lock().unwrap().clone();
        let in_box = if mode == Mode::Draft {
            "half typed".to_owned()
        } else {
            typed
        };
        Ok(match self.harness {
            Harness::Codex => {
                let working = if mode == Mode::Working {
                    "• Working (3s • esc to interrupt)\n"
                } else {
                    ""
                };
                format!("{working}\u{1b}[1m› \u{1b}[0m{in_box}\n  gpt-5 · 100% left\n")
            }
            _ => format!("⏺ Done.\n{rule}\n❯ {in_box}\n{rule}\n  ? for shortcuts\n"),
        })
    }

    fn send(&self, bytes: &[u8]) -> std::io::Result<()> {
        self.sent.lock().unwrap().push(bytes.to_vec());
        let mut mode = self.mode.lock().unwrap();
        if bytes == keys::ESCAPE && *mode == Mode::Working {
            *mode = Mode::Compacts;
            return Ok(());
        }
        if bytes == b"\r" {
            let line = std::mem::take(&mut *self.typed.lock().unwrap());
            if line.starts_with("/compact") && *mode == Mode::Compacts {
                let marker = match self.harness {
                    Harness::Codex => "{\"type\":\"compacted\",\"payload\":{}}\n",
                    _ => "{\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n",
                };
                let mut f = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&self.transcript)
                    .unwrap();
                std::io::Write::write_all(&mut f, marker.as_bytes()).unwrap();
            }
            return Ok(());
        }
        if !bytes.starts_with(b"\x1b") {
            self.typed
                .lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(bytes));
        }
        Ok(())
    }
    fn foreground(&self) -> zetty_agent_core::foreground::PaneForeground {
        zetty_agent_core::foreground::PaneForeground::Unknown
    }

    fn detached_work(&self) -> bool {
        false
    }
}

const CLAUDE_CHAT: &str = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n\
{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[]}}\n";
const CODEX_CHAT: &str = "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n";

/// A home holding one conversation, and the agent that has it.
fn conversation(home: &Path, harness: Harness, text: Option<&str>) -> (AgentInfo, PathBuf) {
    let path = match harness {
        Harness::Codex => home.join(".codex/sessions/2026/12/19/rollout-t-s1.jsonl"),
        _ => home.join(".claude/projects/-w/s1.jsonl"),
    };
    if let Some(text) = text {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
    }
    let agent = AgentInfo {
        harness,
        session: "s1".into(),
        cwd: Some("/w".into()),
        config: None,
    };
    (agent, path)
}

fn not_cancelled() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn compacts_a_resting_claude() {
    let home = private_dir("zco");
    let (agent, path) = conversation(home.path(), Harness::Claude, Some(CLAUDE_CHAT));
    let pane = FakeAgent::new(Harness::Claude, Mode::Compacts, &path);
    let r = compact(&pane, home.path(), &agent, false, &TIMING, &not_cancelled());
    assert_eq!(r, PaneResult::Compacted);
    let sent = pane.sent();
    assert!(
        sent[0].starts_with(b"/compact Write this summary"),
        "{sent:?}"
    );
    assert_eq!(sent[1], b"\r", "text and Enter in separate writes");
}

#[test]
fn compacts_codex() {
    let home = private_dir("zco");
    let (agent, path) = conversation(home.path(), Harness::Codex, Some(CODEX_CHAT));
    let pane = FakeAgent::new(Harness::Codex, Mode::Compacts, &path);
    let r = compact(&pane, home.path(), &agent, false, &TIMING, &not_cancelled());
    assert_eq!(r, PaneResult::Compacted);
    assert_eq!(pane.sent()[0], b"/compact");
}

#[test]
fn a_draft_is_never_typed_over() {
    let home = private_dir("zco");
    let (agent, path) = conversation(home.path(), Harness::Claude, Some(CLAUDE_CHAT));
    let pane = FakeAgent::new(Harness::Claude, Mode::Draft, &path);
    let r = compact(&pane, home.path(), &agent, false, &TIMING, &not_cancelled());
    assert_eq!(
        r,
        PaneResult::Failed("its prompt box holds a draft or a question".into())
    );
    assert!(pane.sent().is_empty(), "nothing typed: {:?}", pane.sent());
}

#[test]
fn a_running_codex_turn_is_interrupted_first() {
    let home = private_dir("zco");
    let (agent, path) = conversation(home.path(), Harness::Codex, Some(CODEX_CHAT));
    let pane = FakeAgent::new(Harness::Codex, Mode::Working, &path);
    let r = compact(&pane, home.path(), &agent, false, &TIMING, &not_cancelled());
    assert_eq!(r, PaneResult::Compacted);
    let sent = pane.sent();
    assert_eq!(sent[0], keys::ESCAPE);
    assert_eq!(sent[1], b"/compact");
}

#[test]
fn a_compaction_that_never_lands_fails_after_resting_reads() {
    let home = private_dir("zco");
    let (agent, path) = conversation(home.path(), Harness::Claude, Some(CLAUDE_CHAT));
    let pane = FakeAgent::new(Harness::Claude, Mode::Ignores, &path);
    let r = compact(&pane, home.path(), &agent, false, &TIMING, &not_cancelled());
    assert_eq!(r, PaneResult::Failed("it did not compact".into()));
}

#[test]
fn a_brand_new_chat_is_skipped() {
    let home = private_dir("zco");
    let user_only = "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n";
    let (agent, path) = conversation(home.path(), Harness::Claude, Some(user_only));
    let pane = FakeAgent::new(Harness::Claude, Mode::Compacts, &path);
    assert_eq!(
        compact(&pane, home.path(), &agent, false, &TIMING, &not_cancelled()),
        PaneResult::Skipped
    );
    let (agent, path) = conversation(home.path(), Harness::Codex, None);
    let pane = FakeAgent::new(Harness::Codex, Mode::Compacts, &path);
    assert_eq!(
        compact(&pane, home.path(), &agent, false, &TIMING, &not_cancelled()),
        PaneResult::Skipped
    );
    assert!(pane.sent().is_empty());
}

#[test]
fn an_already_compact_chat_types_nothing() {
    let home = private_dir("zco");
    let compact_already =
        format!("{CLAUDE_CHAT}{{\"type\":\"system\",\"subtype\":\"compact_boundary\"}}\n");
    let (agent, path) = conversation(home.path(), Harness::Claude, Some(&compact_already));
    let pane = FakeAgent::new(Harness::Claude, Mode::Compacts, &path);
    assert_eq!(
        compact(&pane, home.path(), &agent, false, &TIMING, &not_cancelled()),
        PaneResult::Compacted
    );
    assert!(pane.sent().is_empty());
}

#[test]
fn submit_refuses_once_cancelled() {
    let home = private_dir("zco");
    let (_, path) = conversation(home.path(), Harness::Claude, Some(CLAUDE_CHAT));
    let pane = FakeAgent::new(Harness::Claude, Mode::Compacts, &path);
    let r = submit(
        &pane,
        "/compact",
        &Harness::Claude,
        false,
        &TIMING,
        &AtomicBool::new(true),
    );
    assert!(r.is_err());
    assert!(pane.sent().is_empty());
}

#[test]
fn own_compaction_is_read_from_the_transcript() {
    let home = private_dir("zco");
    let (agent, path) = conversation(home.path(), Harness::Claude, Some(CLAUDE_CHAT));
    let from = transcript_end(home.path(), &agent);
    assert!(from.is_some());
    let writer = {
        let path = path.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            std::io::Write::write_all(
                &mut f,
                b"{\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n",
            )
            .unwrap();
        })
    };
    let r = await_own(home.path(), &agent, from, &TIMING, &not_cancelled());
    writer.join().unwrap();
    assert_eq!(r, PaneResult::Compacted);
    let quick = Timing {
        deadline: Duration::from_millis(200),
        ..TIMING
    };
    assert_eq!(
        await_own(
            home.path(),
            &agent,
            transcript_end(home.path(), &agent),
            &quick,
            &not_cancelled()
        ),
        PaneResult::Failed("it did not compact itself within 5 minutes".into())
    );
}

#[test]
fn a_cancelled_attempt_never_interrupts_a_turn() {
    let home = private_dir("zco");
    let (_, path) = conversation(home.path(), Harness::Claude, Some(CLAUDE_CHAT));
    let pane = FakeAgent::new(Harness::Claude, Mode::Working, &path);
    let r = submit(
        &pane,
        "/compact",
        &Harness::Claude,
        true,
        &TIMING,
        &AtomicBool::new(true),
    );
    assert!(r.is_err());
    assert!(pane.sent().is_empty(), "{:?}", pane.sent());
}

/// A pane that takes text but not keys: the holder went away mid-attempt.
struct KeysFail(FakeAgent);

impl Pane for KeysFail {
    fn screen(&self) -> std::io::Result<String> {
        self.0.screen()
    }

    fn send(&self, bytes: &[u8]) -> std::io::Result<()> {
        if bytes.starts_with(b"\x1b") || bytes == keys::CTRL_C {
            return Err(std::io::Error::other("gone"));
        }
        self.0.send(bytes)
    }
    fn foreground(&self) -> zetty_agent_core::foreground::PaneForeground {
        zetty_agent_core::foreground::PaneForeground::Unknown
    }

    fn detached_work(&self) -> bool {
        false
    }
}

#[test]
fn a_key_that_cannot_be_sent_fails_as_the_app_does() {
    let home = private_dir("zco");
    let (_, path) = conversation(home.path(), Harness::Codex, Some(CODEX_CHAT));
    let pane = KeysFail(FakeAgent::new(Harness::Codex, Mode::Working, &path));
    let r = submit(
        &pane,
        "/compact",
        &Harness::Codex,
        true,
        &TIMING,
        &not_cancelled(),
    );
    assert_eq!(r, Err("its screen could not be read".to_owned()));
}

#[test]
fn an_unknown_transcript_end_is_never_read_from_the_start() {
    // An earlier compaction's marker, then more said since: read from its
    // start, the old marker would pass for this compaction.
    let home = private_dir("zco");
    let old = format!(
        "{CLAUDE_CHAT}{{\"type\":\"system\",\"subtype\":\"compact_boundary\"}}\n{CLAUDE_CHAT}"
    );
    let (agent, _) = conversation(home.path(), Harness::Claude, Some(&old));
    assert_eq!(
        await_own(home.path(), &agent, None, &TIMING, &not_cancelled()),
        PaneResult::Failed("its transcript could not be read".into())
    );
}

fn private_dir(prefix: &str) -> tempfile::TempDir {
    let d = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::set_permissions(
        d.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    d
}
