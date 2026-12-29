//! A server pane as the agent core's `Pane`: its holder's screen and input.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use zetty_agent_core::compact::SCREEN_READ;
use zetty_agent_core::foreground::{PaneForeground, ProcessTable, front_from_holder};
use zetty_agent_core::seams::Pane;
use zetty_model::prompt_box;
use zetty_proto::local::socket_path;
use zetty_proto::{Frame, Msg};

use crate::client::Conn;
use crate::registry::holder_call;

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

    fn foreground(&self) -> PaneForeground {
        match holder_call(&self.holders, &self.session, Msg::Info, HOLDER_TIMEOUT) {
            Ok(Msg::InfoReply(info)) => front_from_holder(
                info.foreground_pgid,
                info.child_pid,
                info.foreground.as_deref(),
            ),
            _ => PaneForeground::Unknown,
        }
    }

    /// One read of the process table on the holder's machine. True when
    /// the session or `ps` could not be read: work not known to be absent
    /// keeps the project awake and is asked about, never counted idle.
    fn detached_work(&self) -> bool {
        let Ok(Msg::InfoReply(info)) =
            holder_call(&self.holders, &self.session, Msg::Info, HOLDER_TIMEOUT)
        else {
            return true;
        };
        ProcessTable::read().is_none_or(|t| t.detached_work(info.child_pid))
    }
}
