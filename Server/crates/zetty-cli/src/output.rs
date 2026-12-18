//! What people read. Scripts use `--json` instead (see each command).

use zetty_proto::SessionInfo;

/// An aligned table of sessions, or what to do when there are none, then a
/// pointer to the JSON form.
pub fn session_table(sessions: &[SessionInfo]) -> String {
    let mut out = String::new();
    if sessions.is_empty() {
        out.push_str("No sessions. Start one with: zetty-rs new\n");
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
        let header = ["NAME", "PID", "SIZE", "COMMAND", "CWD"].map(String::from);
        let mut widths = header.clone().map(|h| h.chars().count());
        for r in &rows {
            for (w, cell) in widths.iter_mut().zip(r) {
                *w = (*w).max(cell.chars().count());
            }
        }
        for r in std::iter::once(&header).chain(&rows) {
            let mut line = String::new();
            for (i, (cell, w)) in r.iter().zip(widths).enumerate() {
                if i + 1 == r.len() {
                    line.push_str(cell);
                } else {
                    line.push_str(&format!("{cell:<w$}  "));
                }
            }
            out.push_str(line.trim_end());
            out.push('\n');
        }
    }
    out.push_str("For scripts: zetty-rs list --json\n");
    out
}
