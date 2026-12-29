import Foundation
internal import ZettyClientC

/// What the server or the client library said went wrong.
public struct ServerError: Error, CustomStringConvertible, Sendable {
    public let message: String
    /// The server's error code (`not_found`, `exists`, …), when it sent one.
    public let code: String?
    public init(message: String, code: String? = nil) {
        self.message = message
        self.code = code
    }
    public var description: String { message }
}

/// Takes a string the library allocated (NULL is nil), and frees it.
func takeString(_ s: UnsafeMutablePointer<CChar>?) -> String? {
    guard let s else { return nil }
    defer { zc_string_free(s) }
    return String(cString: s)
}

/// The library's error out-parameter, as a `ServerError`.
func failure(_ error: UnsafeMutablePointer<CChar>?, _ fallback: String) -> ServerError {
    ServerError(message: takeString(error) ?? fallback)
}

/// One connection to a server, for requests (`Msg` JSON in, the reply out).
/// Requests on it are serialized by the library; a request that times out
/// or is interrupted ends the connection, and later requests say to
/// reconnect (the server's replies carry no request id). Blocking: keep it
/// off the main thread.
public final class ServerConnection: @unchecked Sendable {
    private let conn: OpaquePointer

    /// The protocol versions this library speaks, e.g. `"1"`.
    public static var protocolRange: String { takeString(zc_protocol()) ?? "" }

    /// Connects to the server listening at `socket` (its `zettyd.sock`);
    /// `client` names this side in the server's logs. `timeout` bounds the
    /// hello and each request (the library's defaults otherwise). A server
    /// on another protocol (one an update left running) throws
    /// `ServerVersionMismatch`.
    public init(socket: String, client: String, timeout: TimeInterval? = nil) throws {
        var error: UnsafeMutablePointer<CChar>?
        var theirs: UInt16 = 0
        let ms = timeout.map { UInt32(clamping: max(1, Int(($0 * 1000).rounded(.up)))) } ?? 0
        guard let conn = zc_connect_within(socket, client, ms, &theirs, &error) else {
            let failed = failure(error, "cannot reach \(socket)")
            if theirs > 0 { throw ServerVersionMismatch(message: failed.message, theirs: Int(theirs)) }
            throw failed
        }
        self.conn = conn
    }

    /// Another server on the tailnet (`peer`, a name from `Peers`), through
    /// the one at `socket`, which dials it only if it admits it; the rest
    /// of this connection talks to the peer. `timeout` bounds the dial, the
    /// hello and each request (the dial gets at least 15 s, past the
    /// server's own). A peer on another protocol throws
    /// `ServerVersionMismatch`.
    public init(socket: String, client: String, peer: String, timeout: TimeInterval) throws {
        var error: UnsafeMutablePointer<CChar>?
        var theirs: UInt16 = 0
        let ms = UInt32(clamping: max(1, Int((timeout * 1000).rounded(.up))))
        guard let conn = zc_connect_peer(socket, client, peer, ms, &theirs, &error) else {
            let failed = failure(error, "cannot reach \(peer)")
            if theirs > 0 { throw ServerVersionMismatch(message: failed.message, theirs: Int(theirs)) }
            throw failed
        }
        self.conn = conn
    }

    /// A server over SSH (7p): `ssh -o BatchMode=yes <host> … zettyd relay`,
    /// never prompting; the connection owns that ssh and ends it when
    /// freed. Throws `ServerVersionMismatch` for a server on another
    /// protocol. Blocking: never on the main thread.
    public init(sshHost host: String, client: String, timeout: TimeInterval) throws {
        var error: UnsafeMutablePointer<CChar>?
        var theirs: UInt16 = 0
        let ms = UInt32(clamping: max(1, Int((timeout * 1000).rounded(.up))))
        guard let conn = zc_connect_ssh(host, client, ms, &theirs, &error) else {
            let failed = failure(error, "cannot reach ssh:\(host)")
            if theirs > 0 { throw ServerVersionMismatch(message: failed.message, theirs: Int(theirs)) }
            throw failed
        }
        self.conn = conn
    }

    deinit { zc_close(conn) }

    /// Sends one message as JSON and returns the reply as JSON. An error
    /// reply is a reply; this throws only when no reply came.
    public func request(_ json: String) throws -> String {
        var error: UnsafeMutablePointer<CChar>?
        guard let reply = takeString(zc_request(conn, json, &error)) else {
            throw failure(error, "no reply")
        }
        return reply
    }

    /// `request(_:)` for a message built as a dictionary. A value JSON
    /// cannot carry (a date, NaN) throws, and nothing is sent.
    public func request(_ msg: [String: Any]) throws -> [String: Any] {
        // An invalid object would raise an Objective-C exception, not throw.
        guard JSONSerialization.isValidJSONObject(msg) else {
            throw ServerError(message: "not a message: a value JSON cannot carry")
        }
        let data = try JSONSerialization.data(withJSONObject: msg)
        let reply = try request(String(decoding: data, as: UTF8.self))
        guard let object = try JSONSerialization.jsonObject(with: Data(reply.utf8)) as? [String: Any] else {
            throw ServerError(message: "the reply is not an object: \(reply)")
        }
        return object
    }

    /// The next message after a `request` whose answer comes in several (a
    /// move's `move_progress`, then `move_sent`). Throws for a lost
    /// connection, a timeout (`setTimeout` bounds each wait) or an
    /// interrupt; the connection is then dead.
    public func next() throws -> [String: Any] {
        var error: UnsafeMutablePointer<CChar>?
        guard let reply = takeString(zc_next(conn, &error)) else {
            throw failure(error, "no reply")
        }
        guard let object = try JSONSerialization.jsonObject(with: Data(reply.utf8)) as? [String: Any] else {
            throw ServerError(message: "the reply is not an object: \(reply)")
        }
        return object
    }

    /// How long a request waits for its reply; 0, infinity (or anything
    /// past what fits in milliseconds) waits for ever, as does a negative or
    /// NaN value. The library's default is 65 s. False once the connection
    /// is lost.
    @discardableResult
    public func setTimeout(_ seconds: TimeInterval) -> Bool {
        zc_set_timeout(conn, Self.millis(seconds))
    }

    /// `seconds` as the library's milliseconds (0: no limit), never trapping.
    static func millis(_ seconds: TimeInterval) -> UInt64 {
        let ms = (seconds * 1000).rounded(.up)
        guard ms.isFinite, ms > 0, ms < Double(UInt64.max) else { return 0 }
        return UInt64(ms)
    }

    /// Ends the connection from any thread without freeing it: a request
    /// blocked on it returns at once with an error.
    public func interrupt() { _ = zc_conn_interrupt(conn) }
}
