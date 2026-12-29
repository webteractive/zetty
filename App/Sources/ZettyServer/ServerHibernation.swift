import Foundation

/// A Server Project's hibernation, run by zettyd (agent-core plan, Task 24):
/// it hands off, puts away, wakes and times `hibernate-after` there, so it
/// goes on with the app quit. Projects and panes are named by zettyd's ids
/// (32 lowercase hex). Blocking: keep these off the main thread. No server
/// answering is `ServerUnreachable`; a refusal is the server's `ServerError`.
public enum ServerHibernation {
    private static let client = "zetty-app"

    /// `Hibernate`: answered at once; the project is put away once every
    /// agent has handed off (the feed's `hibernated`), or left awake when
    /// one fails (its pane's `failed`). `own` is the asking pane; its answer
    /// is `compact` or `none`.
    public static func hibernate(socket: String, project: String, handoff: Bool, own: String?,
                                 timeout: TimeInterval) throws -> (compacting: Int, own: String?) {
        var msg: [String: Any] = ["type": "hibernate", "project": project, "handoff": handoff]
        if let own { msg["own"] = own }
        let reply = try ask(socket: socket, msg, expecting: "hibernating", timeout: timeout)
        return ((reply["compacting"] as? NSNumber)?.intValue ?? 0, reply["own"] as? String)
    }

    /// `CancelHibernate`. A project no longer preparing (its run just
    /// ended either way) is not an error: there is nothing left to stop.
    public static func cancel(socket: String, project: String, timeout: TimeInterval) throws {
        do {
            _ = try ask(socket: socket, ["type": "cancel_hibernate", "project": project],
                        expecting: "hibernate_cancelled", timeout: timeout)
        } catch let error as ServerError where error.code == "not_found" {}
    }

    /// `Wake` with `mode` `resume`, `fresh` or `shell`; how many agents are
    /// being typed back in.
    @discardableResult
    public static func wake(socket: String, project: String, mode: String, timeout: TimeInterval) throws -> Int {
        let reply = try ask(socket: socket, ["type": "wake", "project": project, "mode": mode],
                            expecting: "woke", timeout: timeout)
        return (reply["agents"] as? NSNumber)?.intValue ?? 0
    }

    /// `WakePane`: the project back as `pane` alone, started as `start`
    /// (`handoff:<pane>`, `fresh:<harness>` or `shell`).
    public static func wakePane(socket: String, project: String, pane: String, start: String,
                                timeout: TimeInterval) throws {
        _ = try ask(socket: socket, ["type": "wake_pane", "project": project, "pane": pane, "start": start],
                    expecting: "woke", timeout: timeout)
    }

    /// `DeleteHandoff`: a waiting handoff thrown away.
    public static func deleteHandoff(socket: String, pane: String, timeout: TimeInterval) throws {
        _ = try ask(socket: socket, ["type": "delete_handoff", "pane": pane], expecting: "edited", timeout: timeout)
    }

    /// `GetHandoffs`: every record of the project, as the agent core's.
    public static func handoffs(socket: String, project: String,
                                timeout: TimeInterval) throws -> [AgentCore.HandoffRecord] {
        let reply = try ask(socket: socket, ["type": "get_handoffs", "project": project],
                            expecting: "handoff_list", timeout: timeout)
        let records = reply["records"] as? [Any] ?? []
        let data = try JSONSerialization.data(withJSONObject: records)
        return try JSONDecoder().decode([AgentCore.HandoffRecord].self, from: data)
    }

    /// `TakeHandoff`: a handoff left waiting on an awake project, started in
    /// a new pane on `account`'s login: the line to type there (nil: a
    /// shell), and whether it resumes the agent's own conversation. zettyd
    /// spends the record.
    public static func takeHandoff(socket: String, pane: String, account: String?,
                                   timeout: TimeInterval) throws -> (line: String?, resuming: Bool) {
        var msg: [String: Any] = ["type": "take_handoff", "pane": pane]
        if let account { msg["account"] = account }
        let reply = try ask(socket: socket, msg, expecting: "handoff_line", timeout: timeout)
        return (reply["line"] as? String, reply["resuming"] as? Bool ?? false)
    }

    /// `OwnHibernation`: from now on the server keeps its own `hibernated`
    /// flag through the app's `ReplaceProject`s. Until zettyd restarts.
    public static func ownHibernation(socket: String, timeout: TimeInterval) throws {
        _ = try ask(socket: socket, ["type": "own_hibernation"], expecting: "edited", timeout: timeout)
    }

    /// `SetSettings`: the values zettyd runs its agent features with, as
    /// the config file writes them.
    /// Whether zettyd needs the app's settings pushed: unless it reads them
    /// from the config file (`from_file`), which the app makes at launch. A
    /// zettyd from before it read the file never says so, and one that does
    /// but finds no file takes a push as "edited" and keeps nothing.
    public static func needsSettingsPush(socket: String, timeout: TimeInterval) throws -> Bool {
        let reply = try ask(socket: socket, ["type": "get_settings"], expecting: "settings", timeout: timeout)
        return reply["from_file"] as? Bool != true
    }

    public static func setSettings(socket: String, values: [String: String], timeout: TimeInterval) throws {
        _ = try ask(socket: socket, ["type": "set_settings", "values": values], expecting: "edited", timeout: timeout)
    }

    private static func ask(socket: String, _ msg: [String: Any], expecting: String,
                            timeout: TimeInterval) throws -> [String: Any] {
        let reply = try ServerConnection.once(socket: socket, client: client, msg, timeout: timeout)
        guard reply["type"] as? String == expecting else {
            throw ServerError(message: reply["message"] as? String ?? "unexpected reply: \(reply)",
                              code: reply["code"] as? String)
        }
        return reply
    }
}

/// What the app shows and what somebody used (`AppUse`), on a connection
/// of its own: zettyd keeps a connection's `on_screen` only while it is
/// open, so a one-off request would forget it at once. Reports go out on a
/// serial queue; a lost connection is opened again at the next report.
public final class ServerUseReporter: @unchecked Sendable {
    private let socket: String
    private let queue = DispatchQueue(label: "co.webteractive.zetty.server-use")
    /// Queue only.
    private var connection: ServerConnection?
    private var stopped = false
    private static let timeout: TimeInterval = 3

    public init(socket: String) { self.socket = socket }

    /// Sends a report in the background.
    public func report(onScreen: [String], used: [String]) {
        queue.async { [self] in _ = send(onScreen: onScreen, used: used) }
    }

    /// Sends a report and waits for its answer: whether zettyd took it.
    @discardableResult
    public func reportNow(onScreen: [String], used: [String]) -> Bool {
        queue.sync { send(onScreen: onScreen, used: used) }
    }

    /// Closes the connection: zettyd forgets what it showed.
    public func stop() {
        queue.sync {
            stopped = true
            connection = nil
        }
    }

    /// Queue only. One retry on a fresh connection when the held one is gone.
    private func send(onScreen: [String], used: [String]) -> Bool {
        guard !stopped else { return false }
        let msg: [String: Any] = ["type": "app_use", "on_screen": onScreen, "used": used]
        for _ in 0..<2 {
            do {
                if connection == nil {
                    connection = try ServerConnection(socket: socket, client: "zetty-app", timeout: Self.timeout)
                }
                let reply = try connection?.request(msg)
                return reply?["type"] as? String == "reported"
            } catch {
                connection = nil
            }
        }
        return false
    }
}
