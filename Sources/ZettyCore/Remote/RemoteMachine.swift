import Foundation

/// Another Mac's Zetty as this one mirrors it. Owned by the connection that
/// feeds it; never written into the local workspace.
public struct RemoteMachine: Codable, Equatable, Sendable {
    public enum State: Codable, Equatable, Sendable {
        case connecting
        case online
        case offline
        /// It answered on another protocol version.
        case needsUpdate(theirs: Int)
        /// It can't join, in plain words (see `PeerAdmission.Refusal.message`).
        case refused(String)
    }

    /// Its machine ID (`RemoteMachineID`, from its hello), which survives
    /// signing in again. A tagged Zetty that never said hello is keyed by its
    /// node ID instead, until it does.
    public let stableID: String
    /// Its Zetty node's stable ID now. Changes when it signs in again.
    public var node: String?
    /// The hello's machine name once known, else Tailscale's host name.
    public var name: String
    public var state: State
    /// When a snapshot last arrived, or Tailscale's LastSeen if never connected.
    public var lastSeen: Date?
    public var workspace: StatusSnapshot?
    /// The address this Mac last dialled it on (its first IPv4), which a
    /// remote pane's relay connects to. Nil until it has been reached.
    public var address: String?
    /// The relay this Mac's server reaches it through ("hkg", "a peer
    /// relay"), nil when direct or not yet known: a relayed link is slow for
    /// moves (0.7 MB/s between two Macs a router kept apart, 2026-12-29).
    public var relay: String?
    /// Whether its Zetty takes commands from this Mac (its hello offers
    /// `remote-control`), so the window may edit its projects. Saved
    /// machines from before the field read as false until the next hello.
    public var takesCommands: Bool {
        get { offersCommands ?? false }
        set { offersCommands = newValue }
    }
    private var offersCommands: Bool?
    /// Whether its Zetty takes a project moved to it (its hello offers
    /// `project-move`). False for a Mac saved before the field.
    public var takesMoves: Bool {
        get { offersMoves ?? false }
        set { offersMoves = newValue }
    }
    private var offersMoves: Bool?

    public init(stableID: String, name: String, state: State, lastSeen: Date?, workspace: StatusSnapshot?,
                address: String? = nil, node: String? = nil) {
        self.stableID = stableID
        self.node = node
        self.name = name
        self.state = state
        self.lastSeen = lastSeen
        self.workspace = workspace
        self.address = address
    }

    /// The connection dropped. "Seen N ago" counts from now if it was online;
    /// a refusal or "needs update" keeps saying why.
    /// The address goes too: it is dialled again on reconnect, and a relay
    /// must never reach whatever answers on a stale one.
    public mutating func markDisconnected(at now: Date) {
        address = nil
        switch state {
        case .refused, .needsUpdate:
            return
        case .online:
            lastSeen = now
            state = .offline
        case .connecting, .offline:
            state = .offline
        }
    }

    /// Panes on that Mac whose agent is waiting on the user.
    public var needsYouCount: Int {
        (workspace?.panes ?? []).filter { $0.agentStatus == AgentStatus.needsAttention.rawValue }.count
    }
}

/// The text on a machine's sidebar header: "2 · 1 needs you", "offline · seen 2h ago".
public enum RemoteMachineSummary {
    public static func text(for machine: RemoteMachine, now: Date) -> String {
        switch machine.state {
        case .connecting:
            return "connecting…"
        case .needsUpdate:
            return "needs update"
        case .refused(let reason):
            return reason
        case .offline:
            guard let seen = machine.lastSeen else { return "offline" }
            return "offline · seen \(ago(from: seen, to: now))"
        case .online:
            let awake = (machine.workspace?.projects ?? []).filter { !$0.hibernated }.count
            let waiting = machine.needsYouCount
            let text = waiting > 0 ? "\(awake) · \(waiting) needs you" : "\(awake)"
            return machine.relay == nil ? text : text + " · via relay"
        }
    }

    private static func ago(from seen: Date, to now: Date) -> String {
        let seconds = Int(now.timeIntervalSince(seen))
        switch seconds {
        case ..<60: return "just now"
        case ..<3_600: return "\(seconds / 60)m ago"
        case ..<86_400: return "\(seconds / 3_600)h ago"
        default: return "\(seconds / 86_400)d ago"
        }
    }
}

/// The last known state of every remote machine, so an offline Mac still shows
/// its projects. Lives at `~/.zetty/remote-machines.json` in the app.
public struct RemoteMachineCache {
    public let url: URL

    public init(url: URL) { self.url = url }

    /// Everything loads as offline: a cached Mac hasn't been reached yet.
    public func load() -> [RemoteMachine] {
        guard let data = try? Data(contentsOf: url),
              let machines = try? JSONDecoder.cache.decode([RemoteMachine].self, from: data) else { return [] }
        return machines.map { var m = $0; m.state = .offline; return m }
    }

    /// Owner-only (0600): it holds other Macs' pane titles and directories.
    /// The temporary file is created 0600 and renamed over the cache, so the
    /// contents are never readable by others, not even for the moment between
    /// a write and a chmod (`.atomic` writes with the umask's 0644 first).
    public func save(_ machines: [RemoteMachine]) {
        guard let data = try? JSONEncoder.cache.encode(machines) else { return }
        let fm = FileManager.default
        try? fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        let temp = url.appendingPathExtension("new-\(UUID().uuidString)")
        guard fm.createFile(atPath: temp.path, contents: data, attributes: [.posixPermissions: 0o600]) else { return }
        if rename(temp.path, url.path) != 0 { try? fm.removeItem(at: temp) }
    }
}

private extension JSONEncoder {
    static var cache: JSONEncoder {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }
}

private extension JSONDecoder {
    static var cache: JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }
}
