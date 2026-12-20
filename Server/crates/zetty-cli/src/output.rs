//! What people read. Scripts use `--json` instead (see each command).

use std::io::Write;

use zetty_proto::SessionInfo;

/// Writes to stdout. A reader that has gone (`| head`) ends the command
/// there, quietly and with 0, as the rest of the output has nowhere to go;
/// any other failure is said, with 1.
pub fn write_stdout(args: std::fmt::Arguments<'_>) {
    let mut stdout = std::io::stdout().lock();
    if let Err(e) = stdout.write_fmt(args).and_then(|_| stdout.flush()) {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
        eprintln!(
            "zetty-rs: cannot write the output: {}",
            crate::client::plain(&e)
        );
        std::process::exit(i32::from(crate::client::EXIT_ERROR));
    }
}

/// `s` with every control character (C0, DEL and C1) shown as `?`: what a
/// server sends, another user's device name among it, never reaches the
/// terminal as an escape sequence.
pub fn printable(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// [`printable`] for text of several lines: newlines and tabs stay.
pub fn printable_text(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                '?'
            } else {
                c
            }
        })
        .collect()
}

/// Rows under a header, each column as wide as its widest cell; the last
/// column is left ragged.
fn table<const N: usize>(header: [&str; N], rows: &[[String; N]]) -> String {
    let header = header.map(String::from);
    let rows: Vec<[String; N]> = rows
        .iter()
        .map(|r| r.clone().map(|c| printable(&c)))
        .collect();
    let rows = rows.as_slice();
    let mut widths = header.clone().map(|h| h.chars().count());
    for r in rows {
        for (w, cell) in widths.iter_mut().zip(r) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let mut out = String::new();
    for r in std::iter::once(&header).chain(rows) {
        let mut line = String::new();
        for (i, (cell, w)) in r.iter().zip(widths).enumerate() {
            if i + 1 == N {
                line.push_str(cell);
            } else {
                line.push_str(&format!("{cell:<w$}  "));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// An aligned table of sessions, or what to do when there are none, then a
/// pointer to the JSON form.
/// This server's agent accounts.
pub fn account_table(accounts: &[serde_json::Value]) -> String {
    if accounts.is_empty() {
        return "No accounts. Agents run under their default login.\n".to_owned();
    }
    let s = |a: &serde_json::Value, k: &str| a[k].as_str().unwrap_or("").to_owned();
    let rows: Vec<[String; 3]> = accounts
        .iter()
        .map(|a| [s(a, "name"), s(a, "harness"), s(a, "config_dir")])
        .collect();
    table(["NAME", "HARNESS", "CONFIG"], &rows)
}

pub fn session_table(sessions: &[SessionInfo]) -> String {
    let mut out = String::new();
    if sessions.is_empty() {
        out.push_str("No sessions. Start one with: zetty-rs session new\n");
    } else {
        let rows: Vec<[String; 5]> = sessions
            .iter()
            .map(|s| {
                [
                    s.name.clone(),
                    s.holder_pid.to_string(),
                    format!("{}x{}", s.cols, s.rows),
                    s.command.join(" "),
                    s.cwd.clone(),
                ]
            })
            .collect();
        out.push_str(&table(["NAME", "PID", "SIZE", "COMMAND", "CWD"], &rows));
    }
    out.push_str("For scripts: zetty-rs session list --json\n");
    out
}

/// This server, then the Zettys on its tailnet (`PeerList` entries), each
/// with how to reach it or why it would be refused.
pub fn server_table(peers: &[serde_json::Value]) -> String {
    let text = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or("").to_owned();
    let mut rows = vec![[
        "local".to_owned(),
        String::new(),
        String::new(),
        "this machine".to_owned(),
    ]];
    for p in peers {
        let state = if p["admitted"] == true {
            if p["online"] == true {
                "reach with --server "
            } else {
                "offline; --server "
            }
            .to_owned()
                + &text(p, "name")
        } else {
            format!("refused: {}", text(p, "refusal"))
        };
        rows.push([text(p, "name"), text(p, "address"), text(p, "os"), state]);
    }
    let mut out = table(["NAME", "ADDRESS", "OS", "STATE"], &rows);
    out.push_str("For scripts: zetty-rs servers --json\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_text_keeps_lines_and_tabs_only() {
        let evil = "one\tok\n\u{1b}]52;c;aGk=\u{7}two\u{9b}31m\r\n";
        assert_eq!(printable_text(evil), "one\tok\n?]52;c;aGk=?two?31m?\n");
    }
}
