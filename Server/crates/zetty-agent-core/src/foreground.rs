//! What a pane is running, from a `ps` snapshot (zmx panes, in the app) or
//! a holder's `Info` (server panes): the app's `ForegroundProcess`.
//!
//! A session's shell owns a terminal; that terminal has one foreground
//! process group, and its leader is "the program running in the pane". A
//! shell as the leader means the pane is at a prompt.

use serde::{Deserialize, Serialize};

/// What has a pane's terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneForeground {
    /// The session's shell: whatever ran in front of it has gone.
    Shell,
    /// A program, by tool name, and its process.
    Tool { name: String, pid: i32 },
    /// The session, its terminal or what is in front could not be read.
    Unknown,
}

/// The columns `ps -axo` is asked for (the app's `ProcessTable.psFormat`):
/// one sweep feeds this and the app's task manager.
pub const PS_FORMAT: &str = "pid=,ppid=,pgid=,stat=,tty=,time=,rss=,command=";

/// `ps`'s tty column for a process with none: "??" on macOS, "?" on Linux.
fn no_terminal(tty: &str) -> bool {
    matches!(tty, "" | "?" | "??")
}

const SHELL_NAMES: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "tcsh", "csh", "login", "-zsh", "-bash", "-fish",
];

/// Interpreters whose argv[0] hides the real tool (`python3 /path/to/tool`).
const INTERPRETERS: &[&str] = &["python", "node", "nodejs", "ruby", "perl", "php"];

/// Whether a tool name is a shell's (the app's `TabTitle.isShellName`).
pub fn is_shell_name(name: &str) -> bool {
    SHELL_NAMES.contains(&name.to_lowercase().as_str())
}

/// A command line's tool: argv[0]'s basename, or for an interpreter the
/// first non-flag argument's (a bare interpreter is its own tool). Split on
/// spaces, as `ps`'s command column only allows.
pub fn tool_name(command_line: &str) -> Option<String> {
    let argv: Vec<&str> = command_line.split(' ').filter(|a| !a.is_empty()).collect();
    let binary = basename(argv.first()?);
    let stripped = binary
        .to_lowercase()
        .trim_matches(|c: char| c.is_ascii_digit() || c == '.')
        .to_owned();
    if !INTERPRETERS.contains(&stripped.as_str()) {
        return Some(binary.to_owned());
    }
    match argv.iter().skip(1).find(|a| !a.starts_with('-')) {
        Some(script) => Some(basename(script).to_owned()),
        None => Some(binary.to_owned()),
    }
}

fn basename(command: &str) -> &str {
    command.rsplit('/').next().unwrap_or(command)
}

/// A server pane's front from its holder: the shell's own group in front is
/// the shell, as is a shell name (a nested `bash`); no group, or a program
/// whose name could not be read, is unknown. The session's own group whose
/// name is not a shell's is that program (`exec claude`, a pane command that
/// is not a shell); unnamed, it is taken as the shell, as an older holder
/// sends no name.
pub fn front_from_holder(
    foreground_pgid: Option<i32>,
    child_pid: i32,
    name: Option<&str>,
) -> PaneForeground {
    let Some(pgid) = foreground_pgid else {
        return PaneForeground::Unknown;
    };
    if pgid == child_pid && name.is_none_or(is_shell_name) {
        return PaneForeground::Shell;
    }
    match name {
        Some(n) if is_shell_name(n) => PaneForeground::Shell,
        Some(n) => PaneForeground::Tool {
            name: n.to_owned(),
            pid: pgid,
        },
        None => PaneForeground::Unknown,
    }
}

#[derive(Clone, Debug)]
struct Row {
    pid: i32,
    ppid: i32,
    pgid: i32,
    stat: String,
    tty: String,
    command: String,
}

/// One `ps -axo PS_FORMAT` snapshot, parsed once and asked per session.
#[derive(Clone, Debug, Default)]
pub struct ProcessTable {
    rows: Vec<Row>,
}

impl ProcessTable {
    pub fn parse(ps_output: &str) -> ProcessTable {
        let rows = ps_output
            .lines()
            .filter_map(|line| {
                let f: Vec<&str> = line.split(' ').filter(|s| !s.is_empty()).collect();
                if f.len() < 8 {
                    return None;
                }
                // The command is the rest of the line, full argv.
                let command = nth_field_rest(line, 7)?.trim().to_owned();
                Some(Row {
                    pid: f[0].parse().ok()?,
                    ppid: f[1].parse().ok()?,
                    pgid: f[2].parse().ok()?,
                    stat: f[3].to_owned(),
                    tty: f[4].to_owned(),
                    command,
                })
            })
            .collect();
        ProcessTable { rows }
    }

    fn session(&self, session_pid: i32) -> Option<&Row> {
        self.rows
            .iter()
            .find(|r| r.pid == session_pid)
            .filter(|r| !no_terminal(&r.tty))
    }

    /// The leader of the session terminal's foreground group.
    fn leader(&self, session: &Row) -> Option<&Row> {
        let front: Vec<&Row> = self
            .rows
            .iter()
            .filter(|r| r.tty == session.tty && r.stat.contains('+'))
            .collect();
        front
            .iter()
            .find(|r| r.pid == r.pgid)
            .or(front.first())
            .copied()
    }

    /// This machine's table now; `None` when `ps` could not be run.
    pub fn read() -> Option<ProcessTable> {
        let out = std::process::Command::new("/bin/ps")
            .args(["-axo", PS_FORMAT])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| ProcessTable::parse(&String::from_utf8_lossy(&out.stdout)))
    }

    /// What has the session's terminal, a shell in front said so positively.
    /// An exited agent not yet reaped (`Z`) is unknown: the shell has not
    /// taken the terminal back.
    pub fn foreground(&self, session_pid: i32) -> PaneForeground {
        let Some(session) = self.session(session_pid) else {
            return PaneForeground::Unknown;
        };
        let Some(leader) = self.leader(session).filter(|l| !l.stat.contains('Z')) else {
            return PaneForeground::Unknown;
        };
        match tool_name(&leader.command) {
            Some(name) if is_shell_name(&name) => PaneForeground::Shell,
            Some(name) => PaneForeground::Tool {
                name,
                pid: leader.pid,
            },
            None => PaneForeground::Unknown,
        }
    }

    /// The tool in front, or `None` for a shell or a session it cannot read.
    pub fn command(&self, session_pid: i32) -> Option<String> {
        self.leader_tool(session_pid).map(|(_, name)| name)
    }

    fn leader_tool(&self, session_pid: i32) -> Option<(&Row, String)> {
        let session = self.session(session_pid)?;
        let leader = self.leader(session)?;
        let name = tool_name(&leader.command)?;
        (!is_shell_name(&name)).then_some((leader, name))
    }

    /// Whether the program in front has work of its own still running: a
    /// child of the leader with no terminal (a dev server an agent left
    /// running). A helper's detached child is not it.
    pub fn detached_work(&self, session_pid: i32) -> bool {
        let Some((leader, _)) = self.leader_tool(session_pid) else {
            return false;
        };
        self.rows
            .iter()
            .any(|r| r.ppid == leader.pid && no_terminal(&r.tty))
    }

    /// Whether the shell, at its prompt, has jobs on its terminal outside
    /// the foreground group (running or stopped; not a zombie).
    pub fn shell_has_jobs(&self, session_pid: i32) -> bool {
        let Some(session) = self.session(session_pid) else {
            return false;
        };
        if self.foreground(session_pid) != PaneForeground::Shell {
            return false;
        }
        self.rows
            .iter()
            .any(|r| r.tty == session.tty && !r.stat.contains('+') && !r.stat.contains('Z'))
    }
}

/// The rest of `line` from its `n`th space-separated field on.
fn nth_field_rest(line: &str, n: usize) -> Option<&str> {
    let mut rest = line.trim_start_matches(' ');
    for _ in 0..n {
        let end = rest.find(' ')?;
        rest = rest[end..].trim_start_matches(' ');
    }
    Some(rest)
}
