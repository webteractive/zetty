import Foundation

/// A pane's agent as zettyd's board shows it (`PaneAgent`).
public struct ServerPaneAgent: Sendable, Equatable {
    public let harness: String
    /// `running`, `idle`, `needs_attention`, or `ended` once it is gone.
    public let state: String
    public let session: String?
    public let cwd: String?
    public let config: String?
    /// When it was last reported, seconds since 1970.
    public let updated: Double

    init?(_ json: Any?) {
        guard let o = json as? [String: Any], let harness = o["harness"] as? String,
              let state = o["state"] as? String else { return nil }
        self.harness = harness
        self.state = state
        session = o["session"] as? String
        cwd = o["cwd"] as? String
        config = o["config"] as? String
        updated = (o["updated"] as? NSNumber)?.doubleValue ?? 0
    }
}

/// One of zettyd's projects as the feed sees it.
public struct ServerProjectState: Sendable, Equatable {
    public let id: String
    public let hibernated: Bool
    /// Pane → `writing`, `failed` or `ready`; panes with none are absent.
    public let handoffs: [String: String]
    /// Every pane of the project, in tab order.
    public let panes: [String]
}

/// What zettyd pushes about its agents and projects, heard over one
/// workspace subscription: statuses, attention, restart and handoff jobs,
/// and each project's hibernation with its panes' handoff states. Ids are
/// zettyd's (32 lowercase hex). It subscribes again every 2 s while the
/// server is away. `deliver` runs on the library's reader thread; after
/// `stop()` returns it is not called again.
public final class ServerAgentFeed: @unchecked Sendable {
    public enum Update: Sendable {
        /// `agent` is nil when the push carried no readable agent.
        case status(pane: String, agent: ServerPaneAgent?)
        case attention(pane: String, raised: Bool, finished: Bool)
        /// `kind`: `restart` or `handoff`; `phase`: `started` or `finished`.
        case job(pane: String, kind: String, phase: String, finish: String?, message: String?)
        /// The workspace again, after a change or a change of handoff states.
        case workspace(seq: UInt64, projects: [ServerProjectState])
    }

    static let retry: TimeInterval = 2

    private let socket: String
    private let client: String
    private let deliver: @Sendable (Update) -> Void
    /// Guards everything below.
    private let lock = NSLock()
    private var stream: ServerStream?
    private var stopped = false
    /// Signalled when the stream ends or the feed stops.
    private let wake = DispatchSemaphore(value: 0)
    /// The last workspace: its seq, and each project's id, flag and panes.
    private var seq: UInt64?
    private var projects: [(id: String, hibernated: Bool, panes: [String])] = []
    private var handoffs: [String: String] = [:]
    /// Each pane's newest `updated` delivered, so a board read at subscribe
    /// never replaces a newer push that beat it here.
    private var delivered: [String: Double] = [:]

    public init(socket: String, client: String, deliver: @escaping @Sendable (Update) -> Void) {
        self.socket = socket
        self.client = client
        self.deliver = deliver
        let thread = Thread { [weak self] in self?.run() }
        thread.name = "zetty.server-agent-feed"
        thread.start()
    }

    deinit { stop() }

    /// Ends the subscription; no update is delivered once it returns. Safe
    /// more than once, from any thread, and from inside `deliver`.
    public func stop() {
        lock.lock()
        guard !stopped else { lock.unlock(); return }
        stopped = true
        let stream = self.stream
        self.stream = nil
        lock.unlock()
        stream?.close()
        wake.signal()
    }

    private var isStopped: Bool {
        lock.lock(); defer { lock.unlock() }
        return stopped
    }

    /// Subscribes, waits for the stream to end, and again after `retry`.
    private func run() {
        while !isStopped {
            if let stream = try? ServerStream.subscribe(socket: socket, client: client, onEvent: { [weak self] in
                self?.heard($0)
            }) {
                lock.lock()
                if stopped {
                    lock.unlock()
                    stream.close()
                    return
                }
                self.stream = stream
                lock.unlock()
                // Pushes carry changes only: what the board already holds
                // (an app relaunched, zettyd running on) is read once here.
                seed()
                wake.wait()
                lock.lock()
                let ended = self.stream
                self.stream = nil
                lock.unlock()
                ended?.close()
            }
            if isStopped { return }
            _ = wake.wait(timeout: .now() + Self.retry)
        }
    }

    private func seed() {
        guard let reply = try? ServerConnection.once(socket: socket, client: client, ["type": "get_agents"],
                                                     timeout: 5),
              reply["type"] as? String == "agents",
              let agents = reply["agents"] as? [String: Any] else { return }
        for (pane, json) in agents {
            guard let agent = ServerPaneAgent(json) else { continue }
            lock.lock()
            let newer = agent.updated > (delivered[pane] ?? -1)
            if newer { delivered[pane] = agent.updated }
            let stopped = self.stopped
            lock.unlock()
            if newer, !stopped { deliver(.status(pane: pane, agent: agent)) }
        }
    }

    private func heard(_ event: ServerEvent) {
        switch event {
        case .control(let json):
            guard let o = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any],
                  let type = o["type"] as? String,
                  let update = update(type, o)
            else { return }
            if !isStopped { deliver(update) }
        case .output:
            break
        case .end:
            wake.signal()
        }
    }

    private func update(_ type: String, _ o: [String: Any]) -> Update? {
        switch type {
        case "agent_status":
            guard let pane = o["pane"] as? String else { return nil }
            let agent = ServerPaneAgent(o["agent"])
            lock.lock()
            delivered[pane] = max(delivered[pane] ?? -1, agent?.updated ?? 0)
            lock.unlock()
            return .status(pane: pane, agent: agent)
        case "agent_attention":
            guard let pane = o["pane"] as? String else { return nil }
            return .attention(pane: pane, raised: o["raised"] as? Bool ?? false,
                              finished: o["finished"] as? Bool ?? false)
        case "agent_job":
            guard let pane = o["pane"] as? String, let kind = o["job"] as? String,
                  let phase = o["phase"] as? String else { return nil }
            return .job(pane: pane, kind: kind, phase: phase,
                        finish: o["finish"] as? String, message: o["message"] as? String)
        case "workspace_changed":
            guard let seq = (o["seq"] as? NSNumber)?.uint64Value,
                  let ws = o["workspace"] as? [String: Any] else { return nil }
            let projects = (ws["projects"] as? [[String: Any]] ?? []).compactMap { p -> (String, Bool, [String])? in
                guard let id = p["id"] as? String else { return nil }
                let panes = (p["tabs"] as? [[String: Any]] ?? []).flatMap { Self.panes(in: $0["root"]) }
                return (id, p["hibernated"] as? Bool ?? false, panes)
            }
            lock.lock()
            self.seq = seq
            self.projects = projects.map { (id: $0.0, hibernated: $0.1, panes: $0.2) }
            lock.unlock()
            return workspace()
        case "handoffs":
            let panes = o["panes"] as? [String: String] ?? [:]
            lock.lock()
            handoffs = panes
            lock.unlock()
            return workspace()
        default:
            return nil
        }
    }

    /// The last workspace with the last handoff states, once one was heard.
    private func workspace() -> Update? {
        lock.lock(); defer { lock.unlock() }
        guard let seq else { return nil }
        return .workspace(seq: seq, projects: projects.map { p in
            ServerProjectState(id: p.id, hibernated: p.hibernated,
                               handoffs: handoffs.filter { p.panes.contains($0.key) }, panes: p.panes)
        })
    }

    /// The pane ids of a tab's tree (`{"pane": …}` or `{"split": …}`), in order.
    static func panes(in node: Any?) -> [String] {
        guard let n = node as? [String: Any] else { return [] }
        if let pane = n["pane"] as? [String: Any], let id = pane["id"] as? String { return [id] }
        if let split = n["split"] as? [String: Any] {
            return panes(in: split["first"]) + panes(in: split["second"])
        }
        return []
    }
}
