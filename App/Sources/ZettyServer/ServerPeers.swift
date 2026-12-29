import Foundation

/// A Zetty server on the tailnet as this Mac's server lists it (`Peers`):
/// admitted only after the server's WhoIs check, with its words when not.
public struct ServerPeer: Sendable, Equatable {
    /// Its device name (`zetty-…`): another device's text, shown as text.
    public let name: String
    public let online: Bool
    public let admitted: Bool
    public let refusal: String?
    /// Its tailnet address, and its node (the stable ID), which the app
    /// matches a Mac's own app row by: one device per machine.
    public let address: String?
    public let node: String?
    /// The relay zettyd's background ping found it reached through ("hkg");
    /// nil when direct or not yet known.
    public let relay: String?

    public init(name: String, online: Bool, admitted: Bool, refusal: String?,
                address: String? = nil, node: String? = nil, relay: String? = nil) {
        self.name = name
        self.online = online
        self.admitted = admitted
        self.refusal = refusal
        self.address = address
        self.node = node
        self.relay = relay
    }

    public init?(json: [String: Any]) {
        guard let name = json["name"] as? String else { return nil }
        self.init(name: name, online: json["online"] as? Bool ?? false,
                  admitted: json["admitted"] as? Bool ?? false, refusal: json["refusal"] as? String,
                  address: json["address"] as? String, node: json["node"] as? String,
                  relay: (json["link"] as? [String: Any]).flatMap { link in
                      (link["direct"] as? Bool) == false ? link["relay"] as? String ?? "a relay" : nil
                  })
    }
}

/// What asking one peer for its status found.
public enum ServerPeerStatus: @unchecked Sendable {
    /// Its `GetStatus` answer (the app's `StatusSnapshot` as JSON).
    case status([String: Any])
    /// It speaks another protocol; `theirs` is the newest it speaks.
    case needsUpdate(theirs: Int)
    case unreachable
}

/// A peer on another protocol version, with the words to show.
public struct ServerVersionMismatch: Error, CustomStringConvertible, Sendable {
    public let message: String
    public let theirs: Int
    public var description: String { message }
}

/// Other machines' Zetty servers, through this Mac's (7n). Blocking: never
/// on the main thread. No server answering is `ServerUnreachable`.
public enum ServerPeers {
    private static let client = "zetty-app"

    /// The `zetty-` peers on this server's tailnet; empty while it runs no node.
    public static func list(socket: String, timeout: TimeInterval) throws -> [ServerPeer] {
        let reply = try ServerConnection.once(socket: socket, client: client, ["type": "peers"], timeout: timeout)
        guard reply["type"] as? String == "peer_list", let peers = reply["peers"] as? [[String: Any]] else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                              code: reply["code"] as? String)
        }
        return peers.compactMap(ServerPeer.init(json:))
    }

    /// Asks each of `names` with `ask`, all at once (one slow peer never
    /// holds up the others), blocking until all have answered.
    public static func statuses(of names: [String],
                                ask: @escaping @Sendable (String) -> ServerPeerStatus) -> [String: ServerPeerStatus] {
        let lock = NSLock()
        nonisolated(unsafe) var found: [String: ServerPeerStatus] = [:]
        let group = DispatchGroup()
        for name in names {
            DispatchQueue.global(qos: .utility).async(group: group) {
                let answer = ask(name)
                lock.withLock { found[name] = answer }
            }
        }
        group.wait()
        return lock.withLock { found }
    }

    /// One peer's status, as `statuses` wants it.
    public static func ask(socket: String, peer: String, timeout: TimeInterval) -> ServerPeerStatus {
        do {
            return .status(try status(socket: socket, peer: peer, timeout: timeout))
        } catch let mismatch as ServerVersionMismatch {
            return .needsUpdate(theirs: mismatch.theirs)
        } catch {
            return .unreachable
        }
    }

    /// The peer's `GetStatus` answer (the app's `StatusSnapshot` as JSON),
    /// dialled through this Mac's server.
    public static func status(socket: String, peer: String, timeout: TimeInterval) throws -> [String: Any] {
        try status(over: ServerConnection(socket: socket, client: client, peer: peer, timeout: timeout))
    }

    /// A server's `GetStatus` answer over a connection already made (an
    /// SSH server's, kept between polls).
    public static func status(over conn: ServerConnection) throws -> [String: Any] {
        let reply = try conn.request(["type": "get_status"])
        guard reply["type"] as? String == "status", let status = reply["status"] as? [String: Any] else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                              code: reply["code"] as? String)
        }
        return status
    }

    /// Connects to an SSH server (7p) as this app's client.
    public static func connect(sshHost host: String, timeout: TimeInterval) throws -> ServerConnection {
        try ServerConnection(sshHost: host, client: client, timeout: timeout)
    }
}
