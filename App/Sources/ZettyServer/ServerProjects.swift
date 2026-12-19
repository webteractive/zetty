import Foundation

/// Switching a project onto the server and back (7j). `project` is one of
/// the app's `workspace.json` projects as a JSON object; `elsewhere` maps a
/// surface's UUID to where it lives (`ServerPanes.elsewhere`). No server
/// answering is `ServerUnreachable`; a refusal is the server's `ServerError`.
public enum ServerProjects {
    private static let client = "zetty-app"

    /// `ImportProject`: the server holds the project from now on.
    public static func importProject(socket: String, project: [String: Any],
                                     elsewhere: [String: [String: String]], timeout: TimeInterval) throws {
        try edited(socket: socket, ["type": "import_project", "project": project, "elsewhere": elsewhere],
                   timeout: timeout)
    }

    /// `ReplaceProject`: the switched project's layout again; the server
    /// starts and ends no session for it.
    public static func replace(socket: String, project: [String: Any],
                               elsewhere: [String: [String: String]], timeout: TimeInterval) throws {
        try edited(socket: socket, ["type": "replace_project", "project": project, "elsewhere": elsewhere],
                   timeout: timeout)
    }

    /// `ExportProject` with `release`: takes the project back from the
    /// server, every session still running, and answers it in the app's
    /// format.
    public static func release(socket: String, project: UUID, timeout: TimeInterval) throws -> [String: Any] {
        // The server writes an id as 32 lower-case hex digits.
        let id = project.uuidString.lowercased().replacingOccurrences(of: "-", with: "")
        let reply = try ServerUnreachable.asking(
            socket: socket, client: client,
            ["type": "export_project", "project": id, "release": true], timeout: timeout)
        guard reply["type"] as? String == "exported", let project = reply["project"] as? [String: Any] else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                              code: reply["code"] as? String)
        }
        return project
    }

    private static func edited(socket: String, _ msg: [String: Any], timeout: TimeInterval) throws {
        let reply = try ServerUnreachable.asking(socket: socket, client: client, msg, timeout: timeout)
        guard reply["type"] as? String == "edited" else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                              code: reply["code"] as? String)
        }
    }
}
