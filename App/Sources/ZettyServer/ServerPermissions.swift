import Foundation

/// The server's holder identity's macOS grants (`GetPermissions` /
/// `RequestPermission`): `{"supported", "grants": [{"kind", "status"}…]}`,
/// read by a holder the server starts for it, since only a process judged
/// as the holder sees the holder's grants. `ZettyCore.HolderGrant` reads it.
public enum ServerPermissions {
    private static let client = "zetty-app"

    public typealias Unreachable = ServerUnreachable

    /// The current report. `timeout` bounds the connect and the reply.
    public static func report(socket: String, timeout: TimeInterval) throws -> [String: Any] {
        try ask(socket: socket, ["type": "get_permissions"], timeout: timeout)
    }

    /// Asks for `kind` as the holder identity (macOS may show its prompt),
    /// then answers the report read after asking.
    public static func request(socket: String, kind: String, timeout: TimeInterval) throws -> [String: Any] {
        try ask(socket: socket, ["type": "request_permission", "kind": kind], timeout: timeout)
    }

    private static func ask(socket: String, _ msg: [String: Any], timeout: TimeInterval) throws -> [String: Any] {
        let reply = try ServerUnreachable.asking(socket: socket, client: client, msg, timeout: timeout)
        guard reply["type"] as? String == "permissions", let report = reply["report"] as? [String: Any] else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)")
        }
        return report
    }
}
