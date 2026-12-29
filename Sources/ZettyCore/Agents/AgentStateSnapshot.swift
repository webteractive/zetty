import Foundation

/// Where a pane's agent state comes from: the app's own agent core (a zmx
/// pane) or zettyd's feed (a server pane).
public enum AgentStateSource: Sendable, Equatable {
    case zmx
    case server
}

/// One pane's agent as its source now shows it; `state` nil when it has none.
public struct AgentStateChange: Sendable, Equatable {
    public var pane: UUID
    public var source: AgentStateSource
    public var state: AgentState?

    public init(pane: UUID, source: AgentStateSource, state: AgentState?) {
        self.pane = pane
        self.source = source
        self.state = state
    }
}

/// The main thread's copy of every pane's agent, which every redraw reads.
/// The boards themselves live in the agent core (zmx panes) and zettyd
/// (server panes); this only mirrors what they answered and pushed.
public struct AgentStateSnapshot: Sendable {
    private var panes: [UUID: (state: AgentState, source: AgentStateSource)] = [:]

    public init() {}

    /// The newest word on the pane wins, whichever source said it.
    public mutating func apply(_ change: AgentStateChange) {
        if let state = change.state, state.kind != nil || state.status != nil {
            panes[change.pane] = (state, change.source)
        } else {
            panes.removeValue(forKey: change.pane)
        }
    }

    /// The pane's agent; an empty state when it has none.
    public func state(for pane: UUID) -> AgentState {
        panes[pane]?.state ?? AgentState()
    }

    public func status(_ pane: UUID) -> AgentStatus? { panes[pane]?.state.status }

    public func kind(_ pane: UUID) -> AgentKind? { panes[pane]?.state.kind }

    /// Forgets `source`'s panes not in `keeping`; the other source's stay.
    public mutating func prune(source: AgentStateSource, keeping: Set<UUID>) {
        panes = panes.filter { $0.value.source != source || keeping.contains($0.key) }
    }
}

extension AgentReport {
    /// This report as the agent core's board reads it (zetty-model's
    /// `AgentReport`): snake-case words, the session's id and cwd apart.
    public func wire(pane: UUID) -> [String: Any] {
        var w: [String: Any] = [
            "pane": pane.uuidString,
            "harness": agent.rawValue,
            "state": state.wireWord,
            "at": at,
            "source": source.wireWord,
        ]
        if let confirmedAt { w["confirmed_at"] = confirmedAt }
        if let session {
            w["session"] = session.id
            if !session.cwd.isEmpty { w["cwd"] = session.cwd }
        }
        if let loop { w["loop"] = loop }
        if let message { w["message"] = message }
        return w
    }
}

extension AgentReport.State {
    var wireWord: String {
        switch self {
        case .running: "running"
        case .idle: "idle"
        case .needsAttention: "needs_attention"
        case .ended: "ended"
        }
    }
}

extension AgentReport.Source {
    var wireWord: String {
        switch self {
        case .hook: "hook"
        case .terminal: "terminal"
        case .mod: "mod"
        }
    }
}

extension AgentState {
    /// A board's agent (the core's or zettyd's `PaneAgent`) as the app's
    /// state; nil for an ended agent or a harness the app does not know.
    public init?(board agent: (harness: String, state: String, session: String?, cwd: String?)) {
        guard let kind = AgentKind(rawValue: agent.harness.lowercased()) else { return nil }
        let status: AgentStatus
        switch agent.state {
        case "running": status = .running
        case "idle": status = .idle
        case "needs_attention": status = .needsAttention
        default: return nil
        }
        self.init(kind: kind, status: status,
                  session: agent.session.map { AgentSession(id: $0, cwd: agent.cwd ?? "") })
    }
}

extension UUID {
    /// A pane or project id as zettyd writes it (the app's UUID without its
    /// hyphens, lowercased); a hyphenated UUID reads too.
    public init?(serverID: String) {
        let hex = serverID.replacingOccurrences(of: "-", with: "")
        guard hex.count == 32, hex.allSatisfy(\.isHexDigit) else { return nil }
        let c = Array(hex)
        let parts = [c[0..<8], c[8..<12], c[12..<16], c[16..<20], c[20..<32]].map { String($0) }
        self.init(uuidString: parts.joined(separator: "-"))
    }

    /// This id as zettyd writes and parses it.
    public var serverID: String {
        uuidString.replacingOccurrences(of: "-", with: "").lowercased()
    }
}
