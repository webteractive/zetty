import Foundation

/// One machine on the tailnet, as Tailscale's status and whois describe it
/// (the same JSON the `tailscale` CLI prints, read from Zetty's own node).
public struct TailscaleNode: Equatable, Sendable {
    /// The node's stable ID (`ID` in status, `Node.StableID` in whois).
    public let stableID: String
    public let hostName: String
    /// MagicDNS name without the trailing dot.
    public let dnsName: String
    /// `macOS`, `iOS`, `linux`, … exactly as Tailscale reports it.
    public let os: String
    public let userID: Int64
    public let tags: [String]
    /// Bare IPs: whois's `/32` and `/128` prefix lengths are stripped.
    public let addresses: [String]
    public let online: Bool
    /// When Tailscale last saw it; nil for Go's zero time, which means never.
    public let lastSeen: Date?

    public init(stableID: String, hostName: String, dnsName: String, os: String, userID: Int64,
                tags: [String], addresses: [String], online: Bool, lastSeen: Date?) {
        self.stableID = stableID
        self.hostName = hostName
        self.dnsName = dnsName
        self.os = os
        self.userID = userID
        self.tags = tags
        self.addresses = addresses
        self.online = online
        self.lastSeen = lastSeen
    }
}

/// The machine's Zetty device's view of the tailnet, as zettyd reports it.
public struct TailscaleStatus: Equatable, Sendable {
    public enum Backend: Equatable, Sendable { case running, stopped, needsLogin, other(String) }

    public let backend: Backend
    /// This Mac. Nil when Tailscale has no node for it: a stopped Tailscale
    /// still reports a `Self`, with an empty `ID`.
    public let me: TailscaleNode?
    /// Every other node, sorted by host name.
    public let peers: [TailscaleNode]
    /// The Tailscale account this node is signed in to (`name@example.com`).
    public let loginName: String?

    public init(backend: Backend, me: TailscaleNode?, peers: [TailscaleNode], loginName: String? = nil) {
        self.backend = backend
        self.me = me
        self.peers = peers
        self.loginName = loginName
    }
}

extension TailscaleStatus {
    /// zettyd's `GetTailnetStatus` answer: zetty-model's `Status`
    /// (`{backend, me, peers, login_name}`, snake_case nodes). No last-seen
    /// times; nil for `null` (no node) or anything else unreadable.
    public static func parseServer(_ data: Data) -> TailscaleStatus? {
        guard let raw = try? JSONDecoder().decode(ServerStatus.self, from: data) else { return nil }
        let backend: Backend = switch raw.backend {
        case "Running": .running
        case "Stopped": .stopped
        case "NeedsLogin": .needsLogin
        case let other: .other(other)
        }
        let peers = raw.peers.map(\.node)
            .sorted { $0.hostName.localizedStandardCompare($1.hostName) == .orderedAscending }
        return TailscaleStatus(backend: backend, me: raw.me?.node, peers: peers, loginName: raw.login_name)
    }
}

extension TailscaleNode {
    /// One node as zettyd sends it (zetty-model's `Node`, snake_case): an
    /// Other Macs caller's, from zettyd's WhoIs. Nil when unreadable.
    public static func parseServer(_ data: Data) -> TailscaleNode? {
        (try? JSONDecoder().decode(ServerNode.self, from: data))?.node
    }
}

private struct ServerStatus: Decodable {
    let backend: String
    let me: ServerNode?
    let peers: [ServerNode]
    let login_name: String?
}

private struct ServerNode: Decodable {
    let stable_id: String
    let host_name: String
    let dns_name: String
    let os: String
    let user_id: Int64
    let tags: [String]
    let addresses: [String]
    let online: Bool
    let last_seen: String?

    var node: TailscaleNode {
        TailscaleNode(stableID: stable_id, hostName: host_name, dnsName: trimDot(dns_name), os: os,
                      userID: user_id, tags: tags, addresses: addresses, online: online,
                      lastSeen: last_seen.flatMap { ISO8601DateFormatter().date(from: $0) })
    }
}

private func trimDot(_ name: String) -> String {
    name.hasSuffix(".") ? String(name.dropLast()) : name
}
