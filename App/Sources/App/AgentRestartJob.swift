import Foundation
import ZettyCore

/// One agent restart (or handoff relaunch) in flight: the loop that ends the
/// pane's agent, types the line that brings one back, and waits for it.
///
/// The decisions are `AgentRelaunch`'s; this does what it says, on a serial
/// queue of its own, and everything mutable here is touched only there. The
/// first version ran a 0.5s timer whose ticks overlapped (a screen read takes
/// up to 2s), sharing its counters across threads, so two ticks could both
/// type the resume.
final class AgentRestartJob: @unchecked Sendable {

    /// How the restart ended.
    enum End: Equatable {
        case outcome(AgentRelaunch.Outcome)
        /// The box held a draft or a question and the caller asked to keep
        /// it (the CLI without --force). Nothing was sent.
        case keptInput
        /// Codex's composer could not be cleared for its quit line, or its
        /// screen could not be read. Nothing was typed.
        case couldNotQuit
        /// No line to bring the agent back with: no session was found for
        /// the pane. Nothing was sent.
        case noLine
    }

    let surfaceID: UUID
    private let queue: DispatchQueue
    private var relaunch: AgentRelaunch
    private var sessionPID: Int32
    private let session: String
    private let zmx: String
    private let agent: AgentKind
    private let newAgent: AgentKind
    private let quit: AgentQuit
    /// The resume (or launch) line; looked up by `findLine` on the first
    /// tick when the caller had none cached.
    private var line: String?
    private let findLine: (() -> String?)?
    private let marker: String
    private let keepingInput: Bool
    private let pollInterval: TimeInterval
    private let onEnd: (AgentRestartJob, End) -> Void
    private var unreadableTicks = 0
    private var inputChecked = false
    private let lock = NSLock()
    private var cancelled = false

    /// `onEnd` is called on the main queue, once, with this job, unless it was
    /// cancelled first.
    init(surfaceID: UUID, relaunch: AgentRelaunch, sessionPID: Int32, session: String, zmx: String,
         agent: AgentKind, returning newAgent: AgentKind, quit: AgentQuit, line: String?,
         findLine: (() -> String?)? = nil, marker: String, keepingInput: Bool, pollInterval: TimeInterval,
         onEnd: @escaping (AgentRestartJob, End) -> Void) {
        self.surfaceID = surfaceID
        self.queue = DispatchQueue(label: "co.webteractive.zetty.agent-restart", qos: .userInitiated)
        self.relaunch = relaunch
        self.sessionPID = sessionPID
        self.session = session
        self.zmx = zmx
        self.agent = agent
        self.newAgent = newAgent
        self.quit = quit
        self.line = line
        self.findLine = findLine
        self.marker = marker
        self.keepingInput = keepingInput
        self.pollInterval = pollInterval
        self.onEnd = onEnd
    }

    func start() { queue.async { self.tick() } }

    /// Stops the loop at its next tick; `onEnd` is not called.
    func cancel() {
        lock.lock(); cancelled = true; lock.unlock()
    }

    private var isCancelled: Bool {
        lock.lock(); defer { lock.unlock() }
        return cancelled
    }

    private var tag: String { "restart: \(surfaceID.uuidString.prefix(8))" }

    private func tick() {
        guard !isCancelled else { return }
        // The way back is settled before the way out is taken. A session
        // lookup reads harness transcripts, which is why it runs here, off
        // the main thread, and not when the button is drawn.
        if line == nil {
            guard let found = findLine?() else { return end(.noLine) }
            line = found
        }
        if keepingInput, !inputChecked {
            inputChecked = true
            if let history = ZmxRunner.historyVT(session: session, zmxPath: zmx, timeout: 2),
               !PromptBox.boxIsEmpty(vtScreen: PromptBox.tail(of: history), agent: agent) {
                return end(.keptInput)
            }
        }
        let step = relaunch.step(readForeground(), now: Date()) { [self] in
            TerminalViewController.agentHasDrawnInput(session: session, agent: newAgent,
                                                      zmxPath: zmx, below: marker)
        }
        switch step {
        case .wait:
            break
        case .terminate(let pid):
            if kill(pid, SIGTERM) == 0 {
                ZettyLog.lifecycle.log("\(tag) sent SIGTERM to \(agent.rawValue) (\(pid))")
            } else {
                // Gone already, most likely: the next reading says.
                ZettyLog.lifecycle.error("\(tag) SIGTERM to \(pid) failed: errno \(errno)")
            }
        case .typeQuit:
            guard case .typed(let text) = quit else { return end(.couldNotQuit) }
            let typed = agent == .codex
                ? ZmxRunner.typeCodexQuit(text, session: session, zmxPath: zmx)
                : { ZmxRunner.sendLine(text, session: session, zmxPath: zmx); return true }()
            guard typed else {
                ZettyLog.lifecycle.error("\(tag) \(agent.rawValue)'s box could not be cleared for \(text)")
                return end(.couldNotQuit)
            }
            ZettyLog.lifecycle.log("\(tag) typed \(text)")
        case .retryQuitEnter:
            if case .typed(let text) = quit,
               let history = ZmxRunner.historyVT(session: session, zmxPath: zmx, timeout: 2),
               PromptBox.boxHolds(text, vtScreen: PromptBox.tail(of: history), agent: agent) {
                ZmxRunner.pressEnterKey(session: session, zmxPath: zmx)
                ZettyLog.lifecycle.log("\(tag) \(text) sat unsent; pressed Enter again")
            }
        case .sendLine:
            guard let line else { return end(.noLine) }
            ZmxRunner.send(session: session, text: ShellLine.typed(line), zmxPath: zmx)
            ZettyLog.lifecycle.log("\(tag) line sent")
        case .finish(let outcome):
            return end(.outcome(outcome))
        }
        queue.asyncAfter(deadline: .now() + pollInterval) { [self] in tick() }
    }

    /// What has the pane's terminal. A reading that cannot place the session
    /// a few times running looks its shell up again: the pid it started with
    /// can be stale (a pane moved onto another zmx gets a new daemon).
    private func readForeground() -> PaneForeground {
        guard let ps = ZmxRunner.psSnapshot(timeout: 2) else { return .unknown }
        let foreground = ForegroundProcess.foreground(forSessionPID: sessionPID, psOutput: ps)
        guard foreground == .unknown else {
            unreadableTicks = 0
            return foreground
        }
        unreadableTicks += 1
        guard unreadableTicks.isMultiple(of: 4),
              let fresh = ZmxRunner.sessionPIDs(zmxPath: zmx)[session], fresh != sessionPID
        else { return foreground }
        ZettyLog.lifecycle.log("\(tag) session shell is now \(fresh), was \(sessionPID)")
        sessionPID = fresh
        return ForegroundProcess.foreground(forSessionPID: fresh, psOutput: ps)
    }

    private func end(_ end: End) {
        DispatchQueue.main.async { [self] in
            guard !isCancelled else { return }
            onEnd(self, end)
        }
    }
}
