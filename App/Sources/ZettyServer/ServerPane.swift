import Foundation
internal import ZettyClientC

/// The app's server panes: one session per pane, named by the app
/// (`ServerPanes.sessionName`), opened on demand and ended on close. Every
/// call blocks on the server: keep them off the main thread.
public enum ServerPane {
    private static let client = "zetty-app"

    /// Attaches to session `name`, creating it first (running `command`, or
    /// the server's login shell when it is empty, in `cwd` with `env`) when
    /// the server has none by that name, unless `create` is false: then
    /// `ServerPaneGone` (a pane coming back to a session that has ended).
    public static func open(
        socket: String, name: String, cwd: String, command: [String] = [], env: [String: String],
        cols: UInt16, rows: UInt16, create: Bool = true, shown: Bool = true,
        onEvent: @escaping @Sendable (ServerEvent) -> Void
    ) throws -> ServerStream {
        let conn = try ServerConnection(socket: socket, client: client)
        let found = try conn.request(["type": "resolve", "name": name])
        if found["type"] as? String != "resolved" {
            guard found["code"] as? String == "not_found" else { throw replyError(found) }
            guard create else { throw ServerPaneGone(name: name) }
            let created = try conn.request([
                "type": "create", "name": name, "cwd": cwd, "command": command,
                "env": env.sorted { $0.key < $1.key }.map { [$0.key, $0.value] },
                "cols": Int(cols), "rows": Int(rows),
            ])
            // `exists`: another open of the same pane won the race.
            guard created["type"] as? String == "created" || created["code"] as? String == "exists" else {
                throw replyError(created)
            }
        }
        return try ServerStream.attach(
            socket: socket, client: client, session: name, cols: cols, rows: rows, shown: shown,
            onEvent: onEvent)
    }

    /// Ends each session; one already gone is not an error. Through zettyd,
    /// which forgets it at once; with zettyd off, restarting or not
    /// answering, through the session's holder itself (`zc_kill`), so a
    /// pane closed or hibernated meanwhile still ends its program.
    /// `timeout` bounds each step: zettyd not answering costs it once, and
    /// the remaining names go straight to their holders.
    public static func kill(socket: String, names: [String], timeout: TimeInterval = 5) {
        guard !names.isEmpty else { return }
        var conn = try? ServerConnection(socket: socket, client: client, timeout: timeout)
        for name in names {
            let answered = (try? conn?.request(["type": "to", "name": name, "msg": ["type": "kill"]])) != nil
            if !answered {
                conn = nil
                killHolder(socket: socket, name: name, timeout: timeout)
            }
        }
    }

    /// Ends session `name` through its holder directly: no zettyd needed.
    @discardableResult
    static func killHolder(socket: String, name: String, timeout: TimeInterval = 5) -> Bool {
        let ms = UInt32(clamping: Int((max(0.001, timeout) * 1000).rounded(.up)))
        var error: UnsafeMutablePointer<CChar>?
        let killed = zc_kill(socket, client, name, ms, &error)
        if !killed { _ = takeString(error) }
        return killed
    }

    /// The session's screen and scrollback, as text or VT sequences.
    /// `timeout` bounds the connect and the wait for the reply (the
    /// library's defaults otherwise).
    public static func capture(socket: String, name: String, vt: Bool,
                               timeout: TimeInterval? = nil) throws -> String {
        let conn = try ServerConnection(socket: socket, client: client, timeout: timeout)
        let reply = try conn.request(["type": "to", "name": name, "msg": ["type": "capture", "vt": vt]])
        guard reply["type"] as? String == "captured", let text = reply["text"] as? String else {
            throw replyError(reply)
        }
        return text
    }

    /// Types `data` into session `name` without attaching (its size is
    /// kept): what ⟳ and the handoffs type into a pane. It goes to the
    /// session's holder directly, so it works while zettyd restarts. False
    /// when the session or its holder does not answer within `timeout`.
    public static func send(socket: String, name: String, data: Data, timeout: TimeInterval) -> Bool {
        let ms = UInt32(clamping: Int((max(0.001, timeout) * 1000).rounded(.up)))
        var error: UnsafeMutablePointer<CChar>?
        let sent = data.withUnsafeBytes { raw in
            zc_send(socket, client, name, raw.bindMemory(to: UInt8.self).baseAddress, raw.count, ms, &error)
        }
        if !sent { _ = takeString(error) }
        return sent
    }

    /// Each live session's program pid (`child_pid`), by session name,
    /// read from the holders' own files beside the socket: a file naming a
    /// running holder, with its socket present (zettyd's `registry.rs`
    /// rule). Local and quick, no server call.
    public static func holderPIDs(socket: String) -> [String: Int32] {
        let holders = (socket as NSString).deletingLastPathComponent + "/holders"
        let files = (try? FileManager.default.contentsOfDirectory(atPath: holders)) ?? []
        var pids: [String: Int32] = [:]
        for file in files where file.hasSuffix(".json") {
            let name = String(file.dropLast(5))
            guard FileManager.default.fileExists(atPath: "\(holders)/\(name).sock"),
                  let data = FileManager.default.contents(atPath: "\(holders)/\(file)"),
                  let info = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let holder = (info["holder_pid"] as? NSNumber)?.int32Value, holder > 0,
                  let child = (info["child_pid"] as? NSNumber)?.int32Value, child > 0,
                  Darwin.kill(holder, 0) == 0 || errno == EPERM
            else { continue }
            pids[name] = child
        }
        return pids
    }

    /// Every session the server runs.
    public static func sessions(socket: String) throws -> [String] {
        let reply = try ServerConnection(socket: socket, client: client).request(["type": "list"])
        guard let list = reply["sessions"] as? [[String: Any]] else { throw replyError(reply) }
        return list.compactMap { $0["name"] as? String }
    }

    /// The sessions of every pane in the server's own workspace (projects
    /// the server owns), which the app must never end as orphans.
    public static func workspaceSessions(socket: String) throws -> Set<String> {
        let reply = try ServerConnection(socket: socket, client: client).request(["type": "get_workspace"])
        guard let workspace = reply["workspace"] else { throw replyError(reply) }
        var found = Set<String>()
        collectSessions(workspace, into: &found)
        return found
    }

    /// Every pane's `session` in the workspace JSON, at any depth (tabs,
    /// split trees, hibernated projects).
    private static func collectSessions(_ value: Any, into found: inout Set<String>) {
        if let object = value as? [String: Any] {
            if let session = object["session"] as? String, object["id"] != nil { found.insert(session) }
            for child in object.values { collectSessions(child, into: &found) }
        } else if let array = value as? [Any] {
            for child in array { collectSessions(child, into: &found) }
        }
    }

    private static func replyError(_ reply: [String: Any]) -> ServerError {
        ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)")
    }
}

/// The session a pane came back to has ended (`ServerPane.open` with
/// `create: false`).
public struct ServerPaneGone: Error, CustomStringConvertible {
    public let name: String
    public var description: String { "the session \(name) has ended" }
}
