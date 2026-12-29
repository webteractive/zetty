import Foundation

/// Scratch panes on zettyd (agent-core plan, Task 25): with `zetty-server`
/// on, the app's throwaway terminals are server panes. Ids are zettyd's (32
/// lowercase hex). Blocking: keep these off the main thread.
public enum ServerScratch {
    private static let client = "zetty-app"

    /// `Scratch`: a scratch project at the user's home with one pane, owned
    /// by `owner` (the app's client token, claimed on its link) so it ends
    /// once the app has been gone a while; nil is the server's own.
    public static func make(socket: String, owner: String?,
                            timeout: TimeInterval) throws -> (project: String, pane: String) {
        var msg: [String: Any] = ["type": "scratch"]
        if let owner { msg["owner"] = owner }
        let reply = try ServerConnection.once(socket: socket, client: client, msg, timeout: timeout)
        guard reply["type"] as? String == "scratch_made",
              let project = reply["project"] as? String, let pane = reply["pane"] as? String else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                              code: reply["code"] as? String)
        }
        return (project, pane)
    }

    /// `ScratchClear`: every scratch project goes; one whose pane runs
    /// something is refused unless `force`.
    public static func clear(socket: String, force: Bool, timeout: TimeInterval) throws {
        let reply = try ServerConnection.once(socket: socket, client: client,
                                              ["type": "scratch_clear", "force": force], timeout: timeout)
        guard reply["type"] as? String == "edited" else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                              code: reply["code"] as? String)
        }
    }
}
