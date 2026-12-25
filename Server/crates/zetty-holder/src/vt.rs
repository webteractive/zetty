//! The session's terminal state. The only file that names libghostty-vt: its
//! API is pre-1.0. `Terminal` is not `Send`, so a session stays on one thread.

use libghostty_vt::Terminal;
use libghostty_vt::effect::{DeviceAttributes, OnDeviceAttributes, OnPtyWrite};
use libghostty_vt::fmt::{Extras, Format, Formatter};
use libghostty_vt::screen::Screen;

/// Lines of scrollback kept per session.
const SCROLLBACK_LINES: usize = 10_000;
/// The byte limit libghostty applies alongside the line limit. Its default
/// is one page (about 1,000 short lines); this is Ghostty's own
/// `scrollback-limit` default, so a session keeps what a Zetty pane keeps.
const SCROLLBACK_BYTES: usize = 10_000_000;

/// Collects what the terminal would send back to the program (query replies).
#[derive(Default)]
struct Replies {
    out: Vec<u8>,
}

impl OnPtyWrite for Replies {
    fn on_pty_write(&mut self, _terminal: &Terminal<'_>, data: &[u8]) {
        self.out.extend_from_slice(data);
    }
}

impl OnDeviceAttributes for Replies {
    fn on_device_attributes(&mut self, _terminal: &Terminal<'_>) -> Option<DeviceAttributes> {
        None // the library's defaults
    }
}

pub struct Vt {
    term: Terminal<'static>,
}

impl Vt {
    pub fn new(cols: u16, rows: u16) -> Result<Self, String> {
        let mut term = Terminal::new(cols, rows).map_err(|e| format!("terminal: {e:?}"))?;
        term.set_scrollback_max_lines(Some(SCROLLBACK_LINES))
            .and_then(|t| t.set_scrollback_max_bytes(Some(SCROLLBACK_BYTES)))
            .map_err(|e| format!("{e:?}"))?;
        term.register_effects(Replies::default())
            .and_then(|e| e.with_on_pty_write())
            .and_then(|e| e.with_on_device_attributes())
            .map_err(|e| format!("effects: {e:?}"))?;
        Ok(Self { term })
    }

    /// Feeds program output in; returns any replies the terminal produced.
    pub fn write(&mut self, data: &[u8]) -> Vec<u8> {
        self.term.vt_write(data);
        self.term
            .effect_handler_mut::<Replies>()
            .map(|r| std::mem::take(&mut r.out))
            .unwrap_or_default()
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<(), String> {
        self.term
            .resize(cols, rows, 0, 0)
            .map_err(|e| format!("{e:?}"))
    }

    /// Screen and scrollback as text and styles only, for a replay in a new
    /// session (no modes, palette or cursor: those belong to the old one).
    pub fn capture_for_replay(&self) -> Result<Vec<u8>, String> {
        let mut f = Formatter::new(&self.term).map_err(|e| format!("{e:?}"))?;
        f.set_unwrap(true)
            .and_then(|f| f.set_format(Format::Vt))
            .and_then(|f| f.set_extras(Extras::NONE))
            .map_err(|e| format!("{e:?}"))?;
        let bytes = f.format_alloc(None).map_err(|e| format!("{e:?}"))?;
        Ok(bytes.to_vec())
    }

    /// The screen, its scrollback and its state for a view `view_cols` by
    /// `view_rows`, drawn from the view's top row. A view taller than the
    /// session (it shares one sized to a smaller view, `server.rs`) shows
    /// the session's rows at its top, held there by a scrolling region, so
    /// the program's cursor moves land where it means them to. A line that
    /// only wrapped stays one line for a view as wide as the session, which
    /// wraps it at the same place and can still reflow or copy it whole
    /// (zmx#303); a wider view gets the session's rows as they are, or
    /// its rows would no longer match the session's. With `clear_history`,
    /// the view's own scrollback goes first (it is sent again).
    pub fn view_snapshot(
        &self,
        view_cols: u16,
        view_rows: u16,
        clear_history: bool,
    ) -> Result<Vec<u8>, String> {
        let err = |e| format!("{e:?}");
        let (cols, rows) = (
            self.term.cols().map_err(err)?,
            self.term.rows().map_err(err)?,
        );
        let primary = self.term.active_screen().map_err(err)? == Screen::Primary;
        let region = self.scrolling_region()?;
        let body = {
            let mut f = Formatter::new(&self.term).map_err(err)?;
            f.set_format(Format::Vt)
                .and_then(|f| f.set_extras(Extras::ALL.difference(Extras::SCROLLING_REGION)))
                .and_then(|f| f.set_trim(false))
                .and_then(|f| f.set_unwrap(view_cols <= cols))
                .map_err(err)?;
            f.format_alloc(None).map_err(err)?.to_vec()
        };
        let mut out = Vec::with_capacity(body.len() + 64);
        out.extend_from_slice(b"\x1b[r\x1b[H\x1b[2J");
        if clear_history {
            out.extend_from_slice(b"\x1b[3J");
        }
        out.extend_from_slice(&body);
        if view_rows > rows && primary {
            // Printed from the top, the screen's rows end at the bottom of
            // what was printed: scroll them up to the view's top. Each of
            // the session's rows takes one of the view's.
            let printed = self.term.total_rows().map_err(err)?;
            let shift = printed
                .min(view_rows as usize)
                .saturating_sub(rows as usize);
            if shift > 0 {
                out.extend_from_slice(format!("\x1b[{view_rows};1H").as_bytes());
                out.extend(std::iter::repeat_n(b'\n', shift));
            }
        }
        let region = region.or((view_rows > rows).then_some((1, rows)));
        if let Some((top, bottom)) = region {
            out.extend_from_slice(format!("\x1b[{top};{bottom}r").as_bytes());
        }
        let (x, y) = (
            self.term.cursor_x().map_err(err)?,
            self.term.cursor_y().map_err(err)?,
        );
        out.extend_from_slice(format!("\x1b[{};{}H", y + 1, x + 1).as_bytes());
        Ok(out)
    }

    /// The program's scrolling region, when it set one (`top`, `bottom`,
    /// from 1). The library has no getter: its formatter writes it.
    fn scrolling_region(&self) -> Result<Option<(u16, u16)>, String> {
        let err = |e| format!("{e:?}");
        let mut f = Formatter::new(&self.term).map_err(err)?;
        f.set_format(Format::Vt)
            .and_then(|f| f.set_extras(Extras::SCROLLING_REGION))
            .map_err(err)?;
        let text = f.format_alloc(None).map_err(err)?.to_vec();
        Ok(decstbm(&text))
    }

    /// Screen and scrollback: plain text, or VT sequences that rebuild it
    /// (styles, modes, palette, cursor) for a client attaching.
    pub fn capture(&self, vt: bool) -> Result<String, String> {
        let mut f = Formatter::new(&self.term).map_err(|e| format!("{e:?}"))?;
        // A line that only wrapped because it was too long stays one line,
        // so the client's terminal rewraps it (zmx#303).
        f.set_unwrap(true).map_err(|e| format!("{e:?}"))?;
        if vt {
            f.set_format(Format::Vt)
                .and_then(|f| f.set_extras(Extras::ALL))
                .map_err(|e| format!("{e:?}"))?;
        } else {
            f.set_format(Format::Plain)
                .and_then(|f| f.set_trim(true))
                .map_err(|e| format!("{e:?}"))?;
        }
        let bytes = f.format_alloc(None).map_err(|e| format!("{e:?}"))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// The last `CSI top;bottom r` in `bytes`.
fn decstbm(bytes: &[u8]) -> Option<(u16, u16)> {
    let mut found = None;
    let mut rest = bytes;
    while let Some(at) = rest.windows(2).position(|w| w == b"\x1b[") {
        rest = &rest[at + 2..];
        let Some(end) = rest
            .iter()
            .position(|b| !(b.is_ascii_digit() || *b == b';'))
        else {
            break;
        };
        if rest[end] == b'r' {
            let params = std::str::from_utf8(&rest[..end]).ok()?;
            if let Some((t, b)) = params.split_once(';')
                && let (Ok(t), Ok(b)) = (t.parse(), b.parse())
            {
                found = Some((t, b));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decstbm_reads_the_region_and_nothing_else() {
        assert_eq!(decstbm(b"ab\x1b[1;31mc\x1b[3;20rd"), Some((3, 20)));
        assert_eq!(decstbm(b"\x1b[0m\x1b[5;9H"), None);
        assert_eq!(decstbm(b""), None);
        assert_eq!(decstbm(b"\x1b[2;9r then \x1b[12"), Some((2, 9)));
    }

    #[test]
    fn a_program_region_is_kept_for_the_view() {
        let mut v = Vt::new(40, 10).unwrap();
        v.write(b"\x1b[2;8r");
        let out = String::from_utf8(v.view_snapshot(40, 10, false).unwrap()).unwrap();
        assert!(out.contains("\x1b[2;8r"), "{out:?}");
    }
}
