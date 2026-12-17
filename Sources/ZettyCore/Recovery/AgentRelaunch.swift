import Foundation

/// What to press in a Codex pane so that `/quit` lands in an empty composer.
///
/// Typed after a draft, `/quit` was submitted WITH it as a prompt, and typed
/// into a question it answered it; either way Codex kept running. Each call
/// reads one screen and names one key; the caller presses it, lets Codex
/// redraw, and asks again until the answer is `.typeQuit`.
public struct CodexBoxClearer: Sendable {

    public enum Key: Equatable, Sendable {
        /// Escape: a turn is running.
        case interrupt
        /// Ctrl+U: the composer holds text. It removes one line a press.
        case clearLine
        /// Escape: something Ctrl+U cannot clear (a question's menu row), or
        /// no composer on screen at all.
        case dismiss
        /// The composer is empty and Codex is at rest.
        case typeQuit
    }

    /// The composer as the last clear left it, to see whether it did anything.
    private var afterClear: String?

    public init() {}

    public mutating func next(vtScreen: String) -> Key {
        if PromptBox.isCodexWorking(vtScreen) { return .interrupt }
        guard let composer = PromptBox.codexComposer(vtScreen) else { return .dismiss }
        if PromptBox.isCodexComposerBlank(vtScreen) { return .typeQuit }
        // A clear that changed nothing met a menu row, not text.
        if composer == afterClear {
            afterClear = nil
            return .dismiss
        }
        afterClear = composer
        return .clearLine
    }
}

/// One agent restart (or handoff relaunch), as decisions made tick by tick
/// from what has the pane's terminal.
///
/// Pure, so every rule below is tested without a pane. The caller polls the
/// process table, hands the reading in, and does what comes back, on ONE
/// serial queue: overlapping ticks once shared these counters across threads,
/// and two of them could both type the line.
///
/// - Quitting: the agent is signalled or typed out once. The line is sent
///   only once the SHELL is positively back in front (`PaneForeground.shell`):
///   an unreadable reading waits, since a line typed into a running agent
///   posts as a chat message.
/// - Coming back: the new agent must be seen on `readySightings` ticks in a
///   row AND have drawn its input before the cover lifts; seen but never
///   drawn, it is uncovered at the deadline.
/// - Each phase has its own budget. They once shared one, and a slow quit
///   left the resume a few seconds, reporting a pane still loading as not
///   back.
public struct AgentRelaunch: Sendable {

    public enum Outcome: Equatable, Sendable {
        case back
        /// Nothing was sent after the quit: the old agent never went.
        case didNotQuit
        /// The line was sent but the new agent never came up.
        case didNotComeBack
    }

    public enum Step: Equatable, Sendable {
        case wait
        /// SIGTERM to this process (the agent's own).
        case terminate(pid: Int32)
        /// Clear the box and type the quit line (`AgentQuit.typed`).
        case typeQuit
        /// Press Enter once if the quit line still sits in the box: one
        /// typed with its Enter can be read as a paste, the Enter kept as a
        /// newline (Codex, 2026-10-18). Never pressed blind.
        case retryQuitEnter
        /// Type the resume (or launch) line into the shell.
        case sendLine
        case finish(Outcome)
    }

    private enum Phase {
        case quitting
        case returning(deadline: Date, sightings: Int)
        case done
    }

    private let agent: AgentKind
    private let newAgent: AgentKind
    private let quit: AgentQuit
    private let quitDeadline: Date
    private let returnTimeout: TimeInterval
    private let readySightings: Int
    private let enterRetryAfter: TimeInterval
    private var phase = Phase.quitting
    private var quitSentAt: Date?
    private var enterRetried = false

    public init(agent: AgentKind, returning newAgent: AgentKind, quit: AgentQuit, start: Date,
                quitTimeout: TimeInterval = 30, returnTimeout: TimeInterval = 60,
                readySightings: Int = 5, enterRetryAfter: TimeInterval = 3) {
        self.agent = agent
        self.newAgent = newAgent
        self.quit = quit
        self.quitDeadline = start + quitTimeout
        self.returnTimeout = returnTimeout
        self.readySightings = readySightings
        self.enterRetryAfter = enterRetryAfter
    }

    /// The next thing to do. `inputDrawn` reads the screen, so it is asked
    /// only once the new agent has been up long enough to matter.
    public mutating func step(_ foreground: PaneForeground, now: Date,
                              inputDrawn: () -> Bool) -> Step {
        switch phase {
        case .done:
            return .wait

        case .quitting:
            if foreground == .shell {
                phase = .returning(deadline: now + returnTimeout, sightings: 0)
                return .sendLine
            }
            if case .tool(let name, let pid) = foreground, name == agent.rawValue {
                guard let sentAt = quitSentAt else {
                    quitSentAt = now
                    switch quit {
                    case .terminate: return .terminate(pid: pid)
                    case .typed: return .typeQuit
                    }
                }
                if case .typed = quit, !enterRetried, now >= sentAt + enterRetryAfter {
                    enterRetried = true
                    return .retryQuitEnter
                }
            }
            return now >= quitDeadline ? finish(.didNotQuit) : .wait

        case .returning(let deadline, let sightings):
            guard case .tool(let name, _) = foreground, name == newAgent.rawValue else {
                // Not up, or it vanished mid-settle: start counting over.
                phase = .returning(deadline: deadline, sightings: 0)
                return now >= deadline ? finish(.didNotComeBack) : .wait
            }
            let seen = sightings + 1
            phase = .returning(deadline: deadline, sightings: seen)
            guard seen >= readySightings, now >= deadline || inputDrawn() else { return .wait }
            return finish(.back)
        }
    }

    private mutating func finish(_ outcome: Outcome) -> Step {
        phase = .done
        return .finish(outcome)
    }
}
