import Foundation

/// A Zetty server on the tailnet as this Mac's server lists it (`Peers`):
/// admitted only after the server's WhoIs check, with its words when not.
public struct ServerPeer: Sendable, Equatable {
    /// Its device name (`zetty-…`): another device's text, shown as text.
    public let name: String
    public let online: Bool
    public let admitted: Bool
    public let refusal: String?

    public init(name: String, online: Bool, admitted: Bool, refusal: String?) {
        self.name = name
        self.online = online
        self.admitted = admitted
        self.refusal = refusal
    }

    public init?(json: [String: Any]) {
        guard let name = json["name"] as? String else { return nil }
        self.init(name: name, online: json["online"] as? Bool ?? false,
                  admitted: json["admitted"] as? Bool ?? false, refusal: json["refusal"] as? String)
    }
}

/// Other machines' Zetty servers, through this Mac's (7n). Blocking: never
/// on the main thread. No server answering is `ServerUnreachable`.
public enum ServerPeers {
    private static let client = "zetty-app"

    /// The `zetty-` peers on this server's tailnet; empty while it runs no node.
    public static func list(socket: String, timeout: TimeInterval) throws -> [ServerPeer] {
        let reply = try ServerUnreachable.asking(socket: socket, client: client, ["type": "peers"], timeout: timeout)
        guard reply["type"] as? String == "peer_list", let peers = reply["peers"] as? [[String: Any]] else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                              code: reply["code"] as? String)
        }
        return peers.compactMap(ServerPeer.init(json:))
    }

    /// The peer's `GetStatus` answer (the app's `StatusSnapshot` as JSON),
    /// dialled through this Mac's server.
    public static func status(socket: String, peer: String, timeout: TimeInterval) throws -> [String: Any] {
        let reply = try ServerConnection(socket: socket, client: client, peer: peer, timeout: timeout)
            .request(["type": "get_status"])
        guard reply["type"] as? String == "status", let status = reply["status"] as? [String: Any] else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply from \(peer)",
                              code: reply["code"] as? String)
        }
        return status
    }
}
