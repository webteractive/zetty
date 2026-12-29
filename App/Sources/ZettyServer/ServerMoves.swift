import Foundation

/// The link between this Mac's zettyd and another's went quiet or was lost
/// while a move was under way: its files may have landed there. The caller
/// treats the move as uncertain, never as failed.
public struct MoveDropped: Error, CustomStringConvertible, Sendable {
    public let message: String
    public init(message: String) { self.message = message }
    public var description: String { message }
}

/// A project's move to another Mac, run by this Mac's zettyd (spec
/// 2026-12-28-move-work-between-macs-design.md): it plans, sends the files
/// to the other Mac's zettyd, and reads back a move that landed here.
/// Blocking: keep these off the main thread. A refusal is the server's
/// `ServerError`.
public enum ServerMoves {
    private static let client = "zetty-app"

    /// How long a move may go without a word from zettyd before it counts
    /// as dropped.
    public static let silence: TimeInterval = 60

    /// `MovePlan`: what a move of `root` to `peer` would send and how, or
    /// why it can't (`refusal`). Changes nothing on either Mac.
    public static func plan(socket: String, root: String, peer: String,
                            timeout: TimeInterval) throws -> [String: Any] {
        let reply = try ServerConnection(socket: socket, client: client, timeout: timeout)
            .request(["type": "move_plan", "root": root, "peer": peer])
        return try expect(reply, "move_planned")["plan"] as? [String: Any] ?? [:]
    }

    /// `MoveSend`: moves `root` to `peer` under move `id`, with `manifest`
    /// (the project's briefs and layout) going along. `progress` hears
    /// bytes sent, bytes in all and files sent as they go. No overall limit:
    /// `silence` without a word, or the connection ending first, throws
    /// `MoveDropped`.
    public static func send(socket: String, id: String, root: String, peer: String, manifest: [String: Any],
                            silence: TimeInterval = ServerMoves.silence,
                            progress: (UInt64, UInt64, UInt64) -> Void) throws -> (path: String, summary: [String: Any]) {
        let conn = try ServerConnection(socket: socket, client: client, timeout: silence)
        let msg: [String: Any] = ["type": "move_send", "id": id, "root": root, "peer": peer, "manifest": manifest]
        // Built before anything is sent, so a bad manifest is not a drop.
        guard JSONSerialization.isValidJSONObject(msg) else {
            throw ServerError(message: "the move's manifest is not JSON")
        }
        var reply: [String: Any]
        do {
            reply = try conn.request(msg)
        } catch {
            throw MoveDropped(message: "no answer from this Mac's server: \(error)")
        }
        while reply["type"] as? String == "move_progress" {
            progress(number(reply["sent"]), number(reply["total"]), number(reply["files"]))
            do {
                reply = try conn.next()
            } catch {
                throw MoveDropped(message: "the move went quiet: \(error)")
            }
        }
        let sent = try expect(reply, "move_sent")
        return (sent["path"] as? String ?? "", sent["summary"] as? [String: Any] ?? [:])
    }

    /// `GetMove`: where move `id` landed on this Mac and the manifest it
    /// brought, as JSON (`MoveManifest`).
    public static func landed(socket: String, id: String, timeout: TimeInterval) throws -> (path: String, manifest: Data) {
        let reply = try ServerConnection(socket: socket, client: client, timeout: timeout)
            .request(["type": "get_move", "id": id])
        let info = try expect(reply, "move_info")
        let manifest = try JSONSerialization.data(withJSONObject: info["manifest"] ?? [String: Any]())
        return (info["path"] as? String ?? "", manifest)
    }

    /// The `Handoff` that asks a server pane's agent for its brief and then
    /// quits it, starting nothing: the move carries the brief to the other
    /// Mac.
    public static func briefOnlyRequest(pane: String, force: Bool) -> [String: Any] {
        ["type": "handoff", "pane": pane, "asking": false, "force": force, "cancel": false, "brief_only": true]
    }

    /// Where the agent core and zettyd write `pane`'s brief
    /// (`zetty_agent_core::lines::brief_path`).
    public static func briefPath(pane: String, home: String) -> String {
        (home as NSString).appendingPathComponent(".zetty/transfers/\(pane).md")
    }

    private static func expect(_ reply: [String: Any], _ type: String) throws -> [String: Any] {
        guard reply["type"] as? String == type else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                              code: reply["code"] as? String)
        }
        return reply
    }

    private static func number(_ value: Any?) -> UInt64 {
        (value as? NSNumber)?.uint64Value ?? 0
    }
}
