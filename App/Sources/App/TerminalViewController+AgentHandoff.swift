import AppKit
import ZettyCore
import ZettyServer

// MARK: - Handing a pane's work to a fresh session

/// The flow behind the gutter's handoff button, `zetty handoff` and the mod's
/// `/z-handoff`, run by the agent core for a zmx pane and by zettyd for a
/// server pane (`+AgentJobs`):
///
/// 1. The agent is asked to write its brief: typed into its box, or, when it
///    asked itself, submitted by the mod.
/// 2. The core waits for the file to exist, hold its size, and the agent to
///    be at rest.
/// 3. It quits the agent and types the launch line under the target login,
///    while the app covers the pane (`jobStarted`).
/// 4. The new session's hook events delete the brief after its first turn.
extension TerminalViewController {

    /// Whether the pane's gutter offers a handoff: a Claude or Codex the
    /// probe sees, which can be told to quit. No session id is needed, since
    /// nothing is resumed.
    func canHandOffAgent(surfaceID: UUID) -> Bool {
        guard let kind = probedResumableKind(for: surfaceID) else { return false }
        return AgentResume.quit(for: kind) != nil
    }

    /// Reads every account and harness a handoff can go to from the core,
    /// off main (a core call never runs on it), into `handoffTargetList`.
    /// At the core's opening and each time the menu is built, so an account
    /// added since shows from the next build on.
    func refreshHandoffTargets() {
        agentCore?.callAsync(.targets) { [weak self] result in
            guard case .success(.targets(let list)) = result else { return }
            DispatchQueue.main.async { self?.handoffTargetList = list }
        }
    }

    /// The handoff menu: a fresh session on the same login, then every
    /// target. `name` is what `zetty handoff --to` takes.
    func agentHandoffMenu(for surfaceID: UUID) -> [(title: String, name: String?)] {
        defer { refreshHandoffTargets() }
        return [("Fresh Session, Same Login", nil)] + handoffTargetList.map { ($0.title, $0.name) }
    }

    /// A handoff was asked for and started: the pane shows none of its
    /// buttons until it ends, and the chip will follow the login it goes to.
    func noteHandoffStarted(_ surfaceID: UUID, to name: String?) {
        agentJobs[surfaceID] = .handoff
        handoffTargets[surfaceID] = name.flatMap { name in handoffTargetList.first { $0.name == name }?.target }
        setNeedsChromeRefresh(tabBar: false, sidebar: false)
    }

    /// The gutter button's pick. A turn in progress is asked about first.
    func handOffAgentPane(surfaceID: UUID, to name: String?, force: Bool = false) {
        guard agentJobs[surfaceID] == nil else { return }
        let route: AgentJobRoute
        switch agentJobRoute(for: surfaceID) {
        case .success(let found): route = found
        case .failure(let refusal):
            return presentAgentRestartFailure(refusal.message, title: AgentJob.handoff.failureTitle)
        }
        // Held while the request is typed, so a second click is ignored.
        agentJobs[surfaceID] = .handoff
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let answer = Self.requestHandoff(route, to: name, asking: false, force: force)
            DispatchQueue.main.async {
                guard let self else { return }
                switch answer {
                case .started, .asked, .cancelled:
                    self.noteHandoffStarted(surfaceID, to: name)
                case .declined:
                    self.endAgentJob(surfaceID, success: nil)
                    if self.confirmInterruptingForHandoff(surfaceID) {
                        self.handOffAgentPane(surfaceID: surfaceID, to: name, force: true)
                    }
                case .refused(let message):
                    self.endAgentJob(surfaceID, success: nil)
                    self.presentAgentRestartFailure(message, title: AgentJob.handoff.failureTitle)
                }
            }
        }
    }

    /// Asks the pane's agent for its brief and quits it, starting nothing: a
    /// move carries the brief to another Mac. `done`, on main: where the
    /// brief is once written, a turn in progress without `force`, or why
    /// not. Never asks anything: the move decides.
    func writeBriefOnly(surfaceID: UUID, force: Bool, done: @escaping (BriefOnlyResult) -> Void) {
        guard agentJobs[surfaceID] == nil else {
            return done(.failed("a restart or handoff is already under way in that pane"))
        }
        let route: AgentJobRoute
        switch agentJobRoute(for: surfaceID) {
        case .success(let found): route = found
        case .failure(let refusal): return done(.failed(refusal.message))
        }
        let pane: String
        switch route {
        case .core(_, let facts, _): pane = facts.pane
        case .server(_, let id): pane = id
        }
        // Waiting before the request: the job's end may come before its answer.
        agentJobs[surfaceID] = .handoff
        briefOnlyWaiters[surfaceID] = (ServerMoves.briefPath(pane: pane, home: NSHomeDirectory()), done)
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let answer = Self.requestHandoff(route, to: nil, asking: false, force: force, briefOnly: true)
            DispatchQueue.main.async {
                guard let self else { return }
                switch answer {
                case .started, .asked:
                    self.noteHandoffStarted(surfaceID, to: nil)
                case .declined, .refused, .cancelled:
                    guard self.briefOnlyWaiters.removeValue(forKey: surfaceID) != nil else { return }
                    self.endAgentJob(surfaceID, success: nil)
                    switch answer {
                    case .declined: done(.declined)
                    case .refused(let message): done(.failed(message))
                    default: done(.failed("the handoff was cancelled"))
                    }
                }
            }
        }
    }

    /// Asks before a handoff interrupts a turn in progress.
    private func confirmInterruptingForHandoff(_ surfaceID: UUID) -> Bool {
        guard !isServingControlRequest else { return false }
        let name = probedResumableKind(for: surfaceID)?.displayName ?? "The agent"
        let alert = NSAlert()
        alert.messageText = "Hand Off Now?"
        alert.informativeText = "\(name) is working. Handing off stops its turn first, then asks it to write the brief."
        alert.addButton(withTitle: "Hand Off")
        alert.addButton(withTitle: "Cancel")
        return alert.runModal() == .alertFirstButtonReturn
    }
}

/// How a brief-only handoff ended (`writeBriefOnly`).
enum BriefOnlyResult: Equatable {
    /// Written at this path, and the agent quit.
    case written(String)
    /// The agent is mid-turn and `force` was not given.
    case declined
    case failed(String)
}
