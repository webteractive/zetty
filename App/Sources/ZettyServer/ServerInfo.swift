import Foundation

/// No server answered: none listening, or none replying in time. A server
/// that answers with an error throws its `ServerError` instead.
public struct ServerUnreachable: Error, CustomStringConvertible, Sendable {
    public let description: String
}

extension ServerConnection {
    /// One request on a fresh connection bounded by `timeout`; any failure
    /// before a reply is `ServerUnreachable`, except a server on another
    /// protocol, which answered: `ServerVersionMismatch`.
    static func once(socket: String, client: String, _ msg: [String: Any],
                     timeout: TimeInterval) throws -> [String: Any] {
        do {
            return try ServerConnection(socket: socket, client: client, timeout: timeout).request(msg)
        } catch let mismatch as ServerVersionMismatch {
            throw mismatch
        } catch {
            throw ServerUnreachable(description: "\(error)")
        }
    }
}

/// What the running server says about itself.
public enum ServerInfo {
    /// Its build (`GetVersion`), e.g. `0.1.0 (4400e3e, 2026-12-19)`. A
    /// server too old to know the question throws its `ServerError`, code
    /// `unsupported`.
    public static func version(socket: String, timeout: TimeInterval) throws -> String {
        let reply = try ServerConnection.once(socket: socket, client: "zetty-app", ["type": "get_version"],
                                                 timeout: timeout)
        guard reply["type"] as? String == "version", let build = reply["server"] as? String else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                              code: reply["code"] as? String)
        }
        return build
    }
}
