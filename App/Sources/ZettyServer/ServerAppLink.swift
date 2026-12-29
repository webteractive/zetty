import Foundation
internal import ZettyClientC

/// This machine's app attached to its server (`AttachApp`): the window verbs
/// any client asks the server for arrive by `next()`, and each is answered
/// with `reply`. Blocking: run `next()` on a thread of its own; `reply` and
/// `interrupt` may come from any thread.
public final class ServerAppLink: @unchecked Sendable {
    /// One window verb to carry out.
    public struct Call: Sendable {
        public let id: UInt64
        public let verb: String
        public let argv: [String]
        /// The caller's folder and `$ZETTY_PANE`, for a local caller only.
        public let cwd: String?
        public let pane: String?
        /// `local`, `relayed` (over SSH) or `peer` (the tailnet).
        public let origin: String
    }

    /// An Other Macs caller zettyd took on 47391 and holds for this app to
    /// take (`ServerRawStream.takeIncoming`) within its window.
    public struct Incoming: Sendable {
        public let id: UInt64
        /// The caller's tailnet address.
        public let address: String
        /// The caller's node as zettyd's WhoIs found it (zetty-model's
        /// `Node`, snake_case JSON), for the app to read.
        public let peer: Data?
    }

    public enum Event: Sendable {
        case call(Call)
        case incoming(Incoming)
    }

    private let link: OpaquePointer

    /// Attaches; a server that is not there, or has another app attached,
    /// throws its reason. `owner`, the app's client token, is claimed on the
    /// link first: the scratch panes zettyd made for it end once the link
    /// has been gone a while (the app quit or crashed).
    public init(socket: String, client: String = "zetty-app", owner: String? = nil) throws {
        var error: UnsafeMutablePointer<CChar>?
        guard let link = zc_app_link_open_owner(socket, client, owner, &error) else {
            throw failure(error, "cannot attach to \(socket)")
        }
        self.link = link
    }

    deinit { zc_app_link_close(link) }

    /// Blocks for the next call or Other Macs caller; throws once the link
    /// has ended (the server went away, or `interrupt`). A call it cannot
    /// read is answered with why at once, never run with what could be read
    /// (argv with a non-string dropped would run the verb bare), and never
    /// left for the caller to wait out; one without an id cannot be answered.
    public func next() throws -> Event {
        while true {
            var error: UnsafeMutablePointer<CChar>?
            guard let json = takeString(zc_app_link_next(link, &error)) else {
                throw failure(error, "the link ended")
            }
            if let incoming = Self.event(json: json) { return incoming }
            guard let object = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
                  let id = (object["id"] as? NSNumber)?.uint64Value else { continue }
            switch Self.read(object) {
            case .success(let read):
                return .call(Call(id: id, verb: read.verb, argv: read.argv, cwd: read.args["cwd"] as? String,
                                  pane: read.args["pane"] as? String, origin: object["origin"] as? String ?? ""))
            case .failure(let why):
                reply(id, output: "", error: why.message)
            }
        }
    }

    /// An `app_incoming` frame as a caller; nil for any other frame, or
    /// one without an id and address.
    static func event(json: String) -> Event? {
        guard let object = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
              object["type"] as? String == "app_incoming",
              let id = (object["id"] as? NSNumber)?.uint64Value,
              let address = object["address"] as? String else { return nil }
        let peer = (object["peer"] as? [String: Any]).flatMap { try? JSONSerialization.data(withJSONObject: $0) }
        return .incoming(Incoming(id: id, address: address, peer: peer))
    }

    private static func read(_ object: [String: Any])
        -> Result<(verb: String, args: [String: Any], argv: [String]), ServerError> {
        guard let verb = object["verb"] as? String else {
            return .failure(ServerError(message: "the app could not read that call: it names no verb"))
        }
        let args: [String: Any]
        switch object["args"] {
        case nil: args = [:]
        case let given as [String: Any]: args = given
        default: return .failure(ServerError(message: "the app could not read that call: its args are not an object"))
        }
        switch args["argv"] {
        case nil: return .success((verb, args, []))
        case let argv as [String]: return .success((verb, args, argv))
        default: return .failure(ServerError(message: "the app runs argv only as a list of strings"))
        }
    }

    /// Answers call `id`, with `status` the command's exit status for a
    /// failure (0: none; 2, a usage error, is the caller's exit 2); false
    /// once the link has ended.
    @discardableResult
    public func reply(_ id: UInt64, output: String, error: String?, status: Int32 = 0) -> Bool {
        zc_app_link_reply(link, id, output, error, status)
    }

    /// Ends the link: a blocked `next()` throws at once, and the server
    /// fails the calls it had not had answered. The handle itself is freed
    /// with the object, once nothing holds it (no `next()` can be inside).
    public func interrupt() { _ = zc_app_link_interrupt(link) }
}
