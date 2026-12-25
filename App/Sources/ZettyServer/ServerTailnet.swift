import Foundation

/// How the machine's Zetty device stands (`Tailnet { tailnet }`): one per
/// machine (`zetty-<machine>`), held by zettyd and shared with the app.
public struct ServerTailnetInfo: Sendable, Equatable {
    /// `Off` (no node), or Tailscale's own: `NeedsLogin`, `Starting`,
    /// `Running`, `Stopped`, …
    public let state: String
    public let name: String?
    public let address: String?
    /// The page that signs the node in, while it waits for one.
    public let authURL: String?
    public let error: String?

    public init(state: String, name: String?, address: String?, authURL: String?, error: String?) {
        self.state = state
        self.name = name
        self.address = address
        self.authURL = authURL
        self.error = error
    }

    /// From a `tailnet` reply; nil for any other.
    public init?(reply: [String: Any]) {
        guard reply["type"] as? String == "tailnet", let t = reply["tailnet"] as? [String: Any],
              let state = t["state"] as? String else { return nil }
        self.init(state: state, name: t["name"] as? String, address: t["address"] as? String,
                  authURL: t["auth_url"] as? String, error: t["error"] as? String)
    }

    public var isOff: Bool { state == "Off" }
    public var isRunning: Bool { state == "Running" }
    public var needsLogin: Bool { state == "NeedsLogin" }
}

/// Asks the server about its own Tailscale node. Blocking: never on the
/// main thread. No server answering is `ServerUnreachable`; a refusal (a
/// server built without its node: `unsupported`) is the server's `ServerError`.
public enum ServerTailnet {
    private static let client = "zetty-app"

    public static func status(socket: String, timeout: TimeInterval) throws -> ServerTailnetInfo {
        try ask(socket, "get_tailnet", timeout)
    }

    /// Starts the node if it is not running; while it waits for a sign-in
    /// the answer carries the page to open.
    public static func login(socket: String, timeout: TimeInterval) throws -> ServerTailnetInfo {
        try ask(socket, "tailnet_login", timeout)
    }

    /// Signs the node out; it keeps running, signed out.
    public static func logout(socket: String, timeout: TimeInterval) throws -> ServerTailnetInfo {
        try ask(socket, "tailnet_logout", timeout)
    }

    /// Names the device (a `zetty-` name): now if the node runs, and at its
    /// every start. A name that is not Zetty's is the server's refusal.
    public static func rename(socket: String, name: String, timeout: TimeInterval) throws -> ServerTailnetInfo {
        try ask(socket, ["type": "rename_tailnet", "name": name], timeout)
    }

    /// What this machine serves its tailnet peers (`SetServing`): the
    /// server protocol (`zetty-server`) and Other Macs callers for the app
    /// (`zetty-serve`). zettyd keeps it across restarts; turning one off
    /// ends what it served.
    public static func setServing(socket: String, server: Bool, app: Bool, timeout: TimeInterval) throws {
        let reply = try ServerConnection.once(socket: socket, client: client,
                                              ["type": "set_serving", "server": server, "app": app],
                                              timeout: timeout)
        guard reply["type"] as? String == "serving" else { throw refusal(reply) }
    }

    /// The node's whole view of the tailnet (`GetTailnetStatus`): zetty-model's
    /// `Status` as JSON (`{backend, me, peers, login_name}`, snake_case
    /// nodes), for the app to read; nil while no node runs.
    public static func fullStatus(socket: String, timeout: TimeInterval) throws -> Data? {
        let reply = try ServerConnection.once(socket: socket, client: client, ["type": "get_tailnet_status"],
                                              timeout: timeout)
        guard reply["type"] as? String == "tailnet_status" else { throw refusal(reply) }
        guard let status = reply["status"], !(status is NSNull) else { return nil }
        return try JSONSerialization.data(withJSONObject: status)
    }

    /// Hands the app's own sign-in (`state`, Tailscale's saved state) to
    /// zettyd once, under the device `name`. zettyd saves it, signs out the
    /// device it had and restarts on it: a connection that ends with no
    /// answer is not yet a failure; the caller judges by zettyd coming back.
    public static func adopt(socket: String, state: Data, name: String, timeout: TimeInterval) throws {
        let hex = state.map { String(format: "%02x", $0) }.joined()
        let reply = try ServerConnection.once(socket: socket, client: client,
                                              ["type": "adopt_tailnet", "state": hex, "name": name], timeout: timeout)
        guard reply["type"] as? String == "adopted" else { throw refusal(reply) }
    }

    private static func ask(_ socket: String, _ type: String, _ timeout: TimeInterval) throws -> ServerTailnetInfo {
        try ask(socket, ["type": type], timeout)
    }

    private static func refusal(_ reply: [String: Any]) -> ServerError {
        ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                    code: reply["code"] as? String)
    }

    private static func ask(_ socket: String, _ msg: [String: Any], _ timeout: TimeInterval) throws -> ServerTailnetInfo {
        let reply = try ServerConnection.once(socket: socket, client: client, msg, timeout: timeout)
        guard let info = ServerTailnetInfo(reply: reply) else { throw refusal(reply) }
        return info
    }
}
