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

    /// How zettyd answered an adoption.
    public struct Adopted: Equatable, Sendable {
        /// zettyd restarted on the sign-in; false when it had adopted that
        /// one already and nothing changed.
        public let restarting: Bool
        /// The device zettyd had could not be signed out (offline): it
        /// stays in the tailnet, unusable, for its owner to remove.
        public let oldDeviceLeft: Bool
    }

    /// An `adopted` reply as read; a field an older zettyd leaves out is
    /// false.
    static func adopted(_ reply: [String: Any]) -> Adopted {
        Adopted(restarting: reply["restarting"] as? Bool == true,
                oldDeviceLeft: reply["old_device_left"] as? Bool == true)
    }

    /// Hands the app's own sign-in (`state`, Tailscale's saved state) to
    /// zettyd once, under the device `name`. zettyd saves it, signs out the
    /// device it had and restarts on it: then this returns only once the
    /// old zettyd is gone (it throws if it stays past `timeout`), so the
    /// caller's next look at zettyd sees the new one.
    public static func adopt(socket: String, state: Data, name: String, timeout: TimeInterval) throws -> Adopted {
        let hex = state.map { String(format: "%02x", $0) }.joined()
        let conn = try ServerConnection(socket: socket, client: client, timeout: timeout)
        let reply = try conn.request(["type": "adopt_tailnet", "state": hex, "name": name])
        guard reply["type"] as? String == "adopted" else { throw refusal(reply) }
        let adopted = adopted(reply)
        guard adopted.restarting else { return adopted }
        guard waitUntilGone(conn, within: timeout) else {
            throw ServerError(message: "Zetty's server took the sign-in but didn't restart on it")
        }
        return adopted
    }

    /// Whether the zettyd behind `conn` exits within `seconds`: asked
    /// about its tailnet every 100 ms until a request fails.
    public static func waitUntilGone(_ conn: ServerConnection, within seconds: TimeInterval) -> Bool {
        let deadline = Date().addingTimeInterval(seconds)
        _ = conn.setTimeout(1)
        while Date() < deadline {
            do {
                _ = try conn.request(["type": "get_tailnet"])
            } catch {
                return true
            }
            Thread.sleep(forTimeInterval: 0.1)
        }
        return false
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
