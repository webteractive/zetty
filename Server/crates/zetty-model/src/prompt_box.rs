//! Reads an agent's input box off a pane's screen (a holder's
//! `Capture { vt: true }`), so nothing is ever typed over a draft or a
//! question. The app's `PromptBox`, rule for rule
//! (`.hydra/rules/hibernation-handoffs.md`).
//!
//! Claude's idle box is a `❯` line between two rules of `─` (the top one
//! may carry the session name). A draft puts text after the `❯`, a question
//! replaces the box with a menu whose selected row reads `❯ 1. Yes`, so
//! only a `❯` followed by nothing but whitespace is empty. Scrollback keeps
//! earlier boxes; the last `❯` line on the screen decides.
//!
//! Codex's composer is the last line starting `›`, with a faint placeholder
//! when it is empty and no rules around it.

use crate::agents::Harness;

const PROMPT: char = '❯';
const CODEX_PROMPT: char = '›';
const RULE: char = '─';
/// How many lines above its input a harness draws its working line, at most.
const INPUT_WINDOW: usize = 12;

/// Keys as the kitty keyboard protocol encodes them, which both harnesses
/// read; a raw `0x03` does nothing in either.
pub mod keys {
    pub const ESCAPE: &[u8] = b"\x1b[27u";
    /// The second try at Escape.
    pub const BARE_ESCAPE: &[u8] = b"\x1b";
    pub const CTRL_C: &[u8] = b"\x1b[99;5u";
    pub const ENTER: &[u8] = b"\x1b[13u";
}

/// Whether a pane's agent can be handed a line to act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    /// An empty box: what is typed now is what gets submitted.
    Ready,
    /// A turn is running. Only Codex shows this; Claude's box looks the
    /// same while it works, and its hooks are what say so.
    Working,
    /// A draft, a question's menu, or a screen that cannot be read.
    Blocked,
}

/// Lines as Swift's `isNewline` splits them: `\r\n` is one break, and a
/// lone `\r` is one too.
fn lines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let is_break = matches!(
            c,
            '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        );
        if is_break {
            out.push(&s[start..i]);
            let mut end = i + c.len_utf8();
            if c == '\r'
                && let Some(&(j, '\n')) = it.peek()
            {
                it.next();
                end = j + 1;
            }
            start = end;
        }
    }
    out.push(&s[start..]);
    out
}

fn first_non_space(line: &str) -> Option<char> {
    line.trim_start().chars().next()
}

/// What follows the line's first non-space character.
fn after_mark(line: &str) -> &str {
    let t = line.trim_start();
    let mut c = t.chars();
    c.next();
    c.as_str()
}

/// A line that starts and ends with `─`, like the box's borders.
fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.starts_with(RULE) && t.ends_with(RULE)
}

/// `true` only when the last `❯` line is empty and framed by rules above and
/// below. Anything unrecognised is `false`.
pub fn is_empty(screen: &str) -> bool {
    let ls = lines(screen);
    let Some(i) = ls.iter().rposition(|l| first_non_space(l) == Some(PROMPT)) else {
        return false;
    };
    if i == 0 || i + 1 >= ls.len() {
        return false;
    }
    after_mark(ls[i]).chars().all(char::is_whitespace) && is_rule(ls[i - 1]) && is_rule(ls[i + 1])
}

/// `is_empty` for a styled screen: faint text (a placeholder) is taken out
/// first. Any faint text passes except a chip (`[Pasted text #1]`,
/// `[Image #1]`) and the queued-message hints, which all begin `Press `: a
/// message the person typed waits behind those.
pub fn is_empty_vt(vt: &str) -> bool {
    if !is_empty(&without_faint_text(vt, false)) {
        return false;
    }
    let plain = without_faint_text(vt, true);
    let Some(input) = lines(&plain)
        .into_iter()
        .rfind(|l| first_non_space(l) == Some(PROMPT))
    else {
        return false;
    };
    let placeholder = after_mark(input).trim();
    !placeholder.starts_with('[') && !placeholder.starts_with("Press ")
}

/// `is_empty_vt` for the harness in the pane. A harness with no reader is
/// never empty: a screen we cannot read may hold a draft.
pub fn is_empty_for(vt: &str, harness: &Harness) -> bool {
    match harness {
        Harness::Claude => is_empty_vt(vt),
        Harness::Codex => {
            !is_codex_working(vt) && !has_codex_terminal_running(vt) && is_codex_composer_blank(vt)
        }
        Harness::Other(_) => false,
    }
}

/// Read before a line is typed into a pane, and after each key sent to
/// clear the way for it. A running Codex terminal does not block: the turn
/// is over.
pub fn readiness(vt: &str, harness: &Harness) -> Readiness {
    match harness {
        Harness::Claude => {
            if is_empty_vt(vt) {
                Readiness::Ready
            } else {
                Readiness::Blocked
            }
        }
        Harness::Codex => {
            if is_codex_working(vt) {
                Readiness::Working
            } else if is_codex_composer_blank(vt) {
                Readiness::Ready
            } else {
                Readiness::Blocked
            }
        }
        Harness::Other(_) => Readiness::Blocked,
    }
}

/// Whether the box holds nothing, whatever else the agent is doing (a
/// working Codex has a composer too, and what is in it was typed).
pub fn box_is_empty(vt: &str, harness: &Harness) -> bool {
    match harness {
        Harness::Claude => is_empty_vt(vt),
        Harness::Codex => is_codex_composer_blank(vt),
        Harness::Other(_) => false,
    }
}

/// Both hints are drawn faint, so they are looked for with faint text kept.
pub fn is_codex_working(vt: &str) -> bool {
    without_faint_text(vt, true).contains("esc to interrupt")
}

/// The whole phrase, since the words alone can be somebody's message.
fn has_codex_terminal_running(vt: &str) -> bool {
    let all = without_faint_text(vt, true);
    all.contains("background terminal running") || all.contains("background terminals running")
}

pub fn is_codex_composer_blank(vt: &str) -> bool {
    let plain = without_faint_text(vt, false);
    lines(&plain)
        .into_iter()
        .rfind(|l| first_non_space(l) == Some(CODEX_PROMPT))
        .is_some_and(|c| after_mark(c).chars().all(char::is_whitespace))
}

/// What to type into a Codex pane so nothing of its is left running when
/// its session ends: Codex's commands belong to its daemon and outlive the
/// pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodexStopStep {
    /// Mid-turn: Escape interrupts it. Look again afterwards.
    Interrupt,
    /// At rest with a terminal still running: `/stop` closes them all.
    Stop,
    Nothing,
}

/// `Stop` only with a blank composer: typed after a draft, `/stop` would be
/// submitted with it as a prompt.
pub fn codex_stop_step(vt: &str) -> CodexStopStep {
    if is_codex_working(vt) {
        CodexStopStep::Interrupt
    } else if has_codex_terminal_running(vt) && is_codex_composer_blank(vt) {
        CodexStopStep::Stop
    } else {
        CodexStopStep::Nothing
    }
}

/// Whether a Codex terminal is still running after its turn.
pub fn codex_background_running(vt: &str) -> bool {
    has_codex_terminal_running(vt)
}

/// Codex's composer and everything drawn below it, faint text left out, or
/// `None` with no composer on screen. A draft runs on below its `›` line,
/// so a clear that removed a line shows here as a change.
pub fn codex_composer(vt: &str) -> Option<String> {
    let plain = without_faint_text(vt, false);
    let ls = lines(&plain);
    let index = ls
        .iter()
        .rposition(|l| first_non_space(l) == Some(CODEX_PROMPT))?;
    Some(
        ls[index..]
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Whether the harness has drawn its input yet, whatever it holds: Claude's
/// `❯` line between its rules, Codex's `›` composer. Only what is below the
/// last line holding `marker` counts, when one does: after `/exit` the old
/// agent's box is still in the scrollback above the line typed.
pub fn shows_input(vt: &str, harness: &Harness, marker: Option<&str>) -> bool {
    let plain = without_faint_text(vt, true);
    let mut ls = lines(&plain);
    if let Some(marker) = marker
        && let Some(typed) = ls.iter().rposition(|l| l.contains(marker))
    {
        ls.drain(..=typed);
    }
    match harness {
        Harness::Claude => {
            let Some(i) = ls.iter().rposition(|l| first_non_space(l) == Some(PROMPT)) else {
                return false;
            };
            i > 0 && i + 1 < ls.len() && is_rule(ls[i - 1]) && is_rule(ls[i + 1])
        }
        Harness::Codex => ls.iter().any(|l| first_non_space(l) == Some(CODEX_PROMPT)),
        Harness::Other(_) => true,
    }
}

/// Whether the agent's input holds exactly `text`, typed and not submitted
/// (a quit line read as a paste keeps its Enter as a newline). False for a
/// screen with no input, such as a shell the agent has already quit to.
pub fn box_holds(vt: &str, harness: &Harness, text: &str) -> bool {
    let plain = without_faint_text(vt, false);
    let ls = lines(&plain);
    let mark = match harness {
        Harness::Claude => PROMPT,
        Harness::Codex => CODEX_PROMPT,
        Harness::Other(_) => return false,
    };
    let Some(i) = ls.iter().rposition(|l| first_non_space(l) == Some(mark)) else {
        return false;
    };
    // Claude's box sits between rules; a shell prompt drawn with ❯ does not.
    if *harness == Harness::Claude
        && !(i > 0 && i + 1 < ls.len() && is_rule(ls[i - 1]) && is_rule(ls[i + 1]))
    {
        return false;
    }
    after_mark(ls[i]).trim() == text
}

/// Whether the harness is compacting now: `Compacting conversation…`
/// (Claude), `Compacting context` (Codex), drawn above the box.
pub fn is_compacting(vt: &str) -> bool {
    above_input(vt).iter().any(|l| l.contains("Compacting"))
}

/// `⎿  Compacted (ctrl+o to see full summary)`: not proof (the transcript
/// is), and not a harness at rest either, since Claude writes its marker
/// late.
pub fn shows_compacted(vt: &str) -> bool {
    above_input(vt).iter().any(|l| l.contains("Compacted"))
}

/// `Not enough messages to compact.`: as compact as it gets, a handoff.
pub fn says_nothing_to_compact(vt: &str) -> bool {
    above_input(vt)
        .iter()
        .any(|l| l.contains("Not enough messages to compact"))
}

/// The non-empty lines from `INPUT_WINDOW` above the input line (`❯` or
/// `›`) to the bottom, counted from the input: beneath the box sit status
/// lines, the permission mode and hooks' lines, and a window from the
/// bottom lost a running compaction behind them. No input line: the last
/// `INPUT_WINDOW` lines.
fn above_input(vt: &str) -> Vec<String> {
    let plain = without_faint_text(vt, true);
    let ls: Vec<&str> = lines(&plain)
        .into_iter()
        .filter(|l| !l.is_empty())
        .collect();
    let start = match ls
        .iter()
        .rposition(|l| matches!(first_non_space(l), Some(PROMPT | CODEX_PROMPT)))
    {
        Some(i) => i.saturating_sub(INPUT_WINDOW),
        None => ls.len().saturating_sub(INPUT_WINDOW),
    };
    ls[start..].iter().map(|l| (*l).to_owned()).collect()
}

/// The end of a pane's history, which is all a reader looks at: cut
/// forward to a line start, so the first line is never half of one.
pub fn tail(history: &[u8], limit: usize) -> String {
    if history.len() <= limit {
        return String::from_utf8_lossy(history).into_owned();
    }
    let slice = &history[history.len() - limit..];
    let start = slice.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
    String::from_utf8_lossy(&slice[start..]).into_owned()
}

/// The screen with every escape sequence removed and, unless `keep_faint`,
/// every run drawn faint (SGR 2) dropped. SGR is read parameter by
/// parameter, so the `2` in a colour like `38;2;136;136;136` is not faint.
pub fn without_faint_text(vt: &str, keep_faint: bool) -> String {
    let chars: Vec<char> = vt.chars().collect();
    let mut out = String::with_capacity(vt.len());
    let mut faint = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\u{1B}' || i + 1 >= chars.len() {
            if keep_faint || !faint || c == '\n' || c == '\r' {
                out.push(c);
            }
            i += 1;
            continue;
        }
        let kind = chars[i + 1];
        i += 2;
        match kind {
            '[' => {
                // CSI: parameters and intermediates, then a final byte in @…~.
                let mut body = String::new();
                while i < chars.len() && !('\u{40}'..='\u{7E}').contains(&chars[i]) {
                    body.push(chars[i]);
                    i += 1;
                }
                let fin = chars.get(i).copied().unwrap_or(' ');
                i += 1;
                let numeric = body
                    .chars()
                    .next()
                    .is_none_or(|b| b.is_ascii_digit() || b == ';');
                if fin == 'm' && numeric {
                    faint = apply_sgr(&body, faint);
                }
            }
            ']' => {
                // OSC: up to BEL or ESC \.
                while i < chars.len() && chars[i] != '\u{07}' && chars[i] != '\u{1B}' {
                    i += 1;
                }
                if i < chars.len() && chars[i] == '\u{1B}' {
                    i += 1;
                }
                i += 1;
            }
            '(' | ')' | '*' | '+' => i += 1,
            _ => {}
        }
    }
    out
}

fn apply_sgr(body: &str, mut faint: bool) -> bool {
    let params: Vec<i64> = if body.is_empty() {
        vec![0]
    } else {
        body.split(';').map(|p| p.parse().unwrap_or(0)).collect()
    };
    let mut i = 0;
    while i < params.len() {
        match params[i] {
            0 | 22 => faint = false,
            2 => faint = true,
            38 | 48 | 58 => {
                // An extended colour: 5;n or 2;r;g;b.
                if let Some(&next) = params.get(i + 1) {
                    i += match next {
                        5 => 2,
                        2 => 4,
                        _ => 1,
                    };
                }
            }
            _ => {}
        }
        i += 1;
    }
    faint
}
