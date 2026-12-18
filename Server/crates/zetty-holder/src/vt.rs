//! The session's terminal state. The only file that names libghostty-vt: its
//! API is pre-1.0. `Terminal` is not `Send`, so a session stays on one thread.

use libghostty_vt::Terminal;
use libghostty_vt::effect::{DeviceAttributes, OnDeviceAttributes, OnPtyWrite};
use libghostty_vt::fmt::{Extras, Format, Formatter};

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
