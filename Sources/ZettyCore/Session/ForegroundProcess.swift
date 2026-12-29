import Foundation

/// Resolves what a preserved pane is actually running, from a `ps` snapshot.
///
/// libghostty exposes no PTY/pid, but a zmx-backed pane does: `zmx list` gives
/// the session's root shell pid. That pid's TTY hosts one foreground process
/// group — its leader is "the CLI running in the pane" (codex, claude, vim …).
/// A shell as the foreground leader means the pane is idle at a prompt.
public enum ForegroundProcess {

    struct Row {
        let pid: Int32
        let ppid: Int32
        let pgid: Int32
        let stat: String
        let tty: String
        let comm: String
    }

    /// The foreground command on the TTY of `sessionPID`, from the output of
    /// `ps -axo` with `ProcessTable.psFormat`. Returns the process-group
    /// leader's tool name, or nil when the pane is idle (shell in the
    /// foreground), the pid is unknown, or it has no TTY.
    public static func command(forSessionPID sessionPID: Int32, psOutput: String) -> String? {
        foregroundLeader(forSessionPID: sessionPID, in: parse(psOutput))?.name
    }

    /// What has the terminal of `sessionPID`, with a shell in front said so
    /// positively rather than inferred from finding nothing.
    ///
    /// `command(forSessionPID:psOutput:)` is nil both for a bare shell and for
    /// a session it cannot read, which is fine for a tab title. A restart
    /// cannot afford that: taking "cannot read" for "the agent has gone" typed
    /// the resume into a running agent, where it posts as a chat message.
    /// An agent that has exited but is not yet reaped (`Z`) is unknown too:
    /// the shell has not taken the terminal back yet.
    public static func foreground(forSessionPID sessionPID: Int32, psOutput: String) -> PaneForeground {
        let rows = parse(psOutput)
        guard let session = rows.first(where: { $0.pid == sessionPID }),
              !session.tty.isEmpty, session.tty != "??" else { return .unknown }
        let front = rows.filter { $0.tty == session.tty && $0.stat.contains("+") }
        guard let leader = front.first(where: { $0.pid == $0.pgid }) ?? front.first,
              !leader.stat.contains("Z"),
              let name = toolName(fromCommandLine: leader.comm) else { return .unknown }
        return TabTitle.isShellName(name) ? .shell : .tool(name: name, pid: leader.pid)
    }

    /// `command(forSessionPID:psOutput:)` for every session at once, parsing
    /// the snapshot a single time: session name → the foreground tool, or ""
    /// for a pane at its bare shell.
    public static func commands(forSessionPIDs sessionPIDs: [String: Int32],
                                psOutput: String) -> [String: String] {
        let rows = parse(psOutput)
        return sessionPIDs.mapValues { foregroundLeader(forSessionPID: $0, in: rows)?.name ?? "" }
    }

    /// Whether the program in the pane's foreground has work of its own still
    /// running: a child of its own with no terminal.
    ///
    /// An agent runs each command it starts as a session of its own, off the
    /// pane's terminal, directly beneath it, while its helpers (MCP servers, a
    /// language server) stay on the terminal. So a dev server an agent
    /// started and left running shows here after its turn has ended, when its
    /// hooks say idle and its prompt box is empty. Read off claude 2.1.292.
    ///
    /// Two things are deliberately not the sign. A different process GROUP:
    /// Codex keeps its helpers in groups of their own, on the terminal. And a
    /// detached process further down: a browser an MCP server launched hangs
    /// off that helper, and is not work that should hold the project awake
    /// (hibernating closes it with everything else beneath the agent). False for an idle shell, whose own jobs
    /// are not this. Codex is never seen here at all: it runs its commands
    /// under a shared daemon, not under the pane (the core's prompt-box reader reads its
    /// screen for that).
    public static func hasDetachedWork(forSessionPID sessionPID: Int32, psOutput: String) -> Bool {
        hasDetachedWork(forSessionPID: sessionPID, in: parse(psOutput))
    }

    /// Whether the shell of `sessionPID`, at its prompt, has jobs: anything
    /// else on its terminal outside the foreground group, running in the
    /// background (`npm run dev &`) or stopped (an editor put away with
    /// ^Z). Ending the session hangs them up. False when a program is in
    /// front (that is `command`'s answer) or the session cannot be read; a
    /// finished job not yet reaped is not one.
    public static func shellHasJobs(forSessionPID sessionPID: Int32, psOutput: String) -> Bool {
        let rows = parse(psOutput)
        guard let session = rows.first(where: { $0.pid == sessionPID }),
              !session.tty.isEmpty, session.tty != "??",
              foreground(forSessionPID: sessionPID, psOutput: psOutput) == .shell else { return false }
        return rows.contains {
            $0.tty == session.tty && !$0.stat.contains("+") && !$0.stat.contains("Z")
        }
    }

    /// `hasDetachedWork(forSessionPID:psOutput:)` for every session at once,
    /// parsing the snapshot a single time: the names of the sessions whose
    /// foreground program has work of its own still running.
    public static func detachedWork(forSessionPIDs sessionPIDs: [String: Int32],
                                    psOutput: String) -> Set<String> {
        let rows = parse(psOutput)
        return Set(sessionPIDs.filter { hasDetachedWork(forSessionPID: $0.value, in: rows) }.keys)
    }

    private static func hasDetachedWork(forSessionPID sessionPID: Int32, in rows: [Row]) -> Bool {
        guard let leader = foregroundLeader(forSessionPID: sessionPID, in: rows) else { return false }
        return rows.contains { $0.ppid == leader.row.pid && $0.tty == "??" }
    }

    /// The process-group leader in the foreground of the session's terminal,
    /// with its tool name; nil when that is a shell at its prompt.
    private static func foregroundLeader(forSessionPID sessionPID: Int32,
                                         in rows: [Row]) -> (row: Row, name: String)? {
        guard let session = rows.first(where: { $0.pid == sessionPID }),
              !session.tty.isEmpty, session.tty != "??" else { return nil }

        let foreground = rows.filter { $0.tty == session.tty && $0.stat.contains("+") }
        guard let leader = foreground.first(where: { $0.pid == $0.pgid }) ?? foreground.first,
              let name = toolName(fromCommandLine: leader.comm),
              !TabTitle.isShellName(name) else { return nil }
        return (leader, name)
    }

    /// Interpreters whose argv[0] hides the real tool (a python CLI's process
    /// is `python3 /path/to/tool`); the first non-flag argument names it.
    private static let interpreters: Set<String> = ["python", "node", "nodejs", "ruby", "perl", "php"]

    /// Resolves a full command line to the tool's display name: argv[0]
    /// basename, or — for interpreters — the first non-flag argument's
    /// basename (a bare interpreter REPL keeps its own name).
    static func toolName(fromCommandLine line: String) -> String? {
        let argv = line.split(separator: " ").map(String.init)
        guard let binary = argv.first.map(basename(of:)) else { return nil }

        // "python3.11" → "python" for the interpreter check only.
        let stripped = binary.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "0123456789."))
        guard interpreters.contains(stripped) else { return binary }
        guard let script = argv.dropFirst().first(where: { !$0.hasPrefix("-") }) else {
            return binary   // interactive REPL — the interpreter is the tool
        }
        return basename(of: script)
    }

    // MARK: - Parsing

    private static func parse(_ output: String) -> [Row] {
        // Shares `ProcessTable.psFormat` with the task manager's sampler so one
        // `ps` sweep feeds both; only four of the eight fields matter here.
        // Command stays last and is taken as the remainder (full argv).
        output.split(separator: "\n").compactMap { line in
            let fields = line.split(separator: " ", maxSplits: 7, omittingEmptySubsequences: true)
            guard fields.count == 8,
                  let pid = Int32(fields[0]), let ppid = Int32(fields[1]),
                  let pgid = Int32(fields[2]) else { return nil }
            return Row(
                pid: pid,
                ppid: ppid,
                pgid: pgid,
                stat: String(fields[3]),
                tty: String(fields[4]),
                comm: fields[7].trimmingCharacters(in: .whitespaces)
            )
        }
    }

    private static func basename(of command: String) -> String {
        command.contains("/") ? URL(fileURLWithPath: command).lastPathComponent : command
    }
}

/// What has a pane's terminal (`ForegroundProcess.foreground`).
public enum PaneForeground: Equatable, Sendable {
    /// The session's shell: whatever ran in front of it has gone.
    case shell
    /// A program, by tool name, and its process.
    case tool(name: String, pid: Int32)
    /// The session, its terminal or what is in front could not be read.
    case unknown
}
