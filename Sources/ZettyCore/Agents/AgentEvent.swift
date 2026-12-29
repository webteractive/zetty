import Foundation

/// A lifecycle event reported by an agent's harness hook (Claude Code, Codex, …).
///
/// The hook forwards a small JSON object per line to Zetty's event sink; each
/// line parses into one `AgentEvent`. Correlation back to a pane is by
/// `surface` when the hook ran in a Zetty pane that injected one, else by
/// `cwd` (the working directory the harness passes).
public struct AgentEvent: Equatable, Sendable {

    /// Lifecycle transitions a hook can report. `ended` clears presence (the
    /// agent exited); the rest map onto `HookEvent` status.
    public enum Kind: String, Sendable, Equatable {
        case running
        case idle
        case needsAttention
        case ended
    }

    public let cwd: String
    public let agent: AgentKind
    public let event: Kind
    /// The pane the hook ran in (from `ZETTY_SURFACE`, or the `ZETTY_CWD_FILE`
    /// stem). nil for a hook helper older than this field; the receiver then
    /// falls back to cwd matching.
    public let surface: UUID?
    /// The harness's own session id (Claude `session_id`, Codex `thread-id`),
    /// validated by `isValidSessionID` so it can be typed into a shell later.
    public let session: String?
    /// The harness's config-dir variable as the hook saw it: "" when unset
    /// (the default login), a path for an account. nil when the helper said
    /// nothing — it predates the field, or the harness hosts no accounts —
    /// which must not be read as "default".
    public let configDirectory: String?
    /// When the hook fired, in epoch seconds with a sub-second fraction (the
    /// helper's `ts`). nil for a line from a helper older than the field.
    public let at: TimeInterval?
    /// The agent loop a tool or permission event came from (`main` or a
    /// subagent id); nil for every other event and for older helpers.
    public let loop: String?

    public init(cwd: String, agent: AgentKind, event: Kind, surface: UUID? = nil,
                session: String? = nil, configDirectory: String? = nil, at: TimeInterval? = nil,
                loop: String? = nil) {
        self.cwd = cwd
        self.agent = agent
        self.event = event
        self.surface = surface
        self.session = session
        self.configDirectory = configDirectory
        self.at = at
        self.loop = loop
    }

    /// This event as a report for the agent core's board. A line with no `ts`
    /// reports time 0, the oldest possible, so replay ages it to idle and any
    /// timed report beats it.
    public func report() -> AgentReport {
        let state: AgentReport.State
        switch event {
        case .running: state = .running
        case .idle: state = .idle
        case .needsAttention: state = .needsAttention
        case .ended: state = .ended
        }
        var report = AgentReport(source: .hook, agent: agent, state: state, at: at ?? 0,
                                 session: session.map { AgentSession(id: $0, cwd: cwd) })
        report.loop = loop
        return report
    }

    /// `[A-Za-z0-9][A-Za-z0-9._-]{0,127}` — everything Claude and Codex emit,
    /// nothing a shell could interpret. It starts with a letter or digit:
    /// after `--resume`, one starting with `-` is read as a flag.
    public static func isValidSessionID(_ raw: String) -> Bool {
        guard let first = raw.unicodeScalars.first, raw.utf8.count <= 128,
              first.isASCII, CharacterSet.alphanumerics.contains(first) else { return false }
        return raw.unicodeScalars.allSatisfy { scalar in
            switch scalar {
            case "A"..."Z", "a"..."z", "0"..."9", ".", "_", "-": return true
            default: return false
            }
        }
    }

    /// The `HookEvent` this maps to, or `nil` for `.ended` (which clears presence).
    public var hookEvent: HookEvent? {
        switch event {
        case .running:        return .running
        case .idle:           return .idle
        case .needsAttention: return .needsAttention
        case .ended:          return nil
        }
    }

    /// Parses one JSON line:
    /// `{"cwd": "...", "agent": "claude", "event": "running", "surface": "<uuid>", "session": "<id>", "config": "<dir>", "ts": 1794726712.125}`.
    /// Returns nil for malformed input, an unknown agent, or an unknown event.
    /// `surface`, `session`, `config` and `ts` are OPTIONAL — a helper predating them, or a
    /// value that fails validation, yields nil for that field without
    /// rejecting the line.
    /// `agent` matches an `AgentKind` raw value or any of its registry `binaryNames`;
    /// `event` accepts a few friendly aliases.
    public static func parse(line: String) -> AgentEvent? {
        let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let data = trimmed.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return nil }

        guard let cwd = (object["cwd"] as? String)?.trimmingCharacters(in: .whitespaces), !cwd.isEmpty,
              let agentRaw = object["agent"] as? String,
              let eventRaw = object["event"] as? String
        else { return nil }

        guard let agent = resolveAgent(agentRaw), let kind = resolveEvent(eventRaw) else { return nil }
        let surface = (object["surface"] as? String).flatMap(UUID.init(uuidString:))
        let session = (object["session"] as? String).flatMap { isValidSessionID($0) ? $0 : nil }
        let at = (object["ts"] as? NSNumber)?.doubleValue
        let loop = (object["loop"] as? String).flatMap { isValidSessionID($0) ? $0 : nil }
        return AgentEvent(cwd: cwd, agent: agent, event: kind, surface: surface, session: session,
                          configDirectory: object["config"] as? String, at: at, loop: loop)
    }

    private static func resolveAgent(_ raw: String) -> AgentKind? {
        if let kind = AgentKind(rawValue: raw.lowercased()) { return kind }
        return AgentRegistry.match(command: raw)?.kind
    }

    private static func resolveEvent(_ raw: String) -> Kind? {
        switch raw.lowercased() {
        case "running", "active", "busy", "start", "pretooluse", "posttooluse", "userpromptsubmit":
            return .running
        case "idle", "stop", "done", "finished":
            return .idle
        case "needsattention", "needs_attention", "attention", "notification", "waiting", "approval":
            return .needsAttention
        case "ended", "end", "exit", "sessionend":
            return .ended
        default:
            return nil
        }
    }
}
