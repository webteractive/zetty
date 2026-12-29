import Foundation
import ZettyCore
import ZettyServer

/// The agent core's board for the app's zmx panes: reports and probe
/// readings go to it on `agentCoreQueue`, in order, and its answers come
/// back to main, where `agentStates` takes them in before anything reads
/// them.
extension TerminalViewController {
    /// Applies `items` to the core's board, in order; `done` gets each
    /// one's result on main once `agentStates` has it (nil where the core
    /// did not answer).
    func applyAgentReports(_ items: [(report: AgentReport, pane: UUID)], replay: Bool,
                           done: @escaping ([AgentApplyResult?]) -> Void) {
        guard !items.isEmpty else { return done([]) }
        guard let core = agentCore else { return done(items.map { _ in nil }) }
        agentCoreQueue.async { [weak self] in
            let answers = items.map { item in
                Self.applied(try? core.call(.applyReport(report: JSONValue(any: item.report.wire(pane: item.pane)),
                                                         replay: replay)),
                             pane: item.pane)
            }
            DispatchQueue.main.async {
                guard let self else { return }
                for answer in answers {
                    if let change = answer?.change { self.agentStates.apply(change) }
                }
                done(answers.map { $0?.result })
            }
        }
    }

    /// A finish seen outside the reports (a notification or a bell): `post`
    /// runs on main when no banner went up for this finish yet.
    func noteAgentFinished(_ pane: UUID, at: TimeInterval, post: @escaping () -> Void) {
        guard let core = agentCore else { return post() }
        agentCoreQueue.async {
            let reply = try? core.call(.noteFinished(pane: pane.uuidString, at: at))
            guard case .finishNoted(true)? = reply else { return }
            DispatchQueue.main.async(execute: post)
        }
    }

    /// The core forgets every pane but `keeping` (closed panes, hibernated
    /// projects).
    func pruneAgentCore(keeping: Set<UUID>) {
        guard let core = agentCore else { return }
        let keeping = keeping.map(\.uuidString)
        agentCoreQueue.async { _ = try? core.call(.prune(keeping: keeping)) }
    }

    /// One probe tick's readings of zmx panes, through the core. Blocking:
    /// called off main, from the probe's own queue.
    nonisolated static func observe(_ readings: [AgentCore.Reading], at: TimeInterval,
                                    core: AgentCore?, queue: DispatchQueue) -> [(AgentStateChange, moved: Bool)] {
        guard let core, !readings.isEmpty else { return [] }
        let reply = queue.sync { try? core.call(.observeForeground(readings: readings, at: at)) }
        guard case .observed(let changes)? = reply else { return [] }
        return changes.compactMap { move in
            guard let pane = UUID(uuidString: move.pane) else { return nil }
            return (AgentStateChange(pane: pane, source: .zmx, state: move.agent.flatMap(AgentState.init(core:))),
                    moved: move.accepted && move.previous != move.state)
        }
    }

    /// A reply to `applyReport` as the app's result and the snapshot's change.
    private nonisolated static func applied(_ reply: CoreReply?, pane: UUID)
        -> (result: AgentApplyResult, change: AgentStateChange)? {
        guard case .applied(let accepted, let previous, _, let raised, let finished, let agent)? = reply else { return nil }
        let state = agent.flatMap(AgentState.init(core:))
        return (AgentApplyResult(accepted: accepted, previous: AgentStatus(core: previous),
                                 state: state ?? AgentState(), raisedAttention: raised, finished: finished),
                AgentStateChange(pane: pane, source: .zmx, state: state))
    }
}

extension AgentState {
    /// The core's board agent as the app's state; nil when it is gone.
    init?(core agent: AgentCore.PaneAgent) {
        self.init(board: (harness: agent.harness, state: agent.state.rawValue, session: agent.session, cwd: agent.cwd))
    }
}

extension AgentStatus {
    /// The core's status word; nil for none or ended.
    init?(core state: AgentCore.State?) {
        switch state {
        case .running: self = .running
        case .idle: self = .idle
        case .needsAttention: self = .needsAttention
        case .ended, nil: return nil
        }
    }
}

extension TerminalViewController {
    /// Every awake pane for the CLI's busy read, split by whose board reads
    /// it: the core's (zmx panes) or zettyd's (server panes).
    func panesForBusyRead() -> (zmx: [UUID], server: [UUID]) {
        var zmx: [UUID] = []
        var server: [UUID] = []
        for id in allSurfaceIDs {
            if workspace.surface(with: id)?.onServer == true { server.append(id) } else { zmx.append(id) }
        }
        return (zmx, server)
    }
}

extension TerminalViewController {
    /// What the app alone sees of a server pane's agent (its title and bell,
    /// a notification, the mod's turn state, a key answering a prompt), told
    /// to zettyd, whose board shows it: it reads none of these itself, and
    /// the app's own hook is quiet in its panes. Its answer comes back
    /// through `ServerAgentFeed`. Never a replay: zettyd's board outlives the
    /// app, so a replayed line would only age what it already holds.
    func reportToServer(_ items: [(report: AgentReport, pane: UUID)]) {
        guard !items.isEmpty, let socket = serverAgentSocket else { return }
        let reports = items.map { item -> [String: Any] in
            var wire = item.report.wire(pane: item.pane)
            wire["pane"] = item.pane.serverID
            return wire
        }
        serverReportQueue.async {
            guard let conn = try? ServerConnection(socket: socket, client: "zetty-app", timeout: 2) else { return }
            for report in reports { _ = try? conn.request(["type": "agent_report", "report": report]) }
        }
    }
}
