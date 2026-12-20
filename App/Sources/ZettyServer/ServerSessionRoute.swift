import Foundation

/// The app's server panes, known by the name their zmx session would have
/// (`zetty-<8 hex>`), so the app's per-session zmx calls (`ZmxRunner`: the
/// session's shell pid, typing, reading its screen, ending it) reach the
/// server for those panes. A name it does not own is not its business: the
/// caller takes its zmx path, unchanged. Thread-safe; empty until the app
/// registers a pane, so with no server pane nothing is routed at all.
public final class ServerSessionRoute: @unchecked Sendable {
    private let lock = NSLock()
    private var socket = ""
    private var names: [String: String] = [:]

    public init() {}

    /// The server's socket (`zettyd.sock`).
    public func configure(socket: String) {
        lock.lock(); defer { lock.unlock() }
        self.socket = socket
    }

    public func register(zmxName: String, serverName: String) {
        lock.lock(); defer { lock.unlock() }
        names[zmxName] = serverName
    }

    public func forget(zmxNames: [String]) {
        lock.lock(); defer { lock.unlock() }
        for name in zmxNames { names[name] = nil }
    }

    /// Whether `zmxName` is a server pane's.
    public func owns(_ zmxName: String) -> Bool {
        lock.lock(); defer { lock.unlock() }
        return names[zmxName] != nil
    }

    private func target(_ zmxName: String) -> (socket: String, name: String)? {
        lock.lock(); defer { lock.unlock() }
        return names[zmxName].map { (socket, $0) }
    }

    /// Each registered pane's program pid, by zmx name, for the sessions
    /// alive right now: read from the holders' files, no server call.
    public func sessionPIDs() -> [String: Int32] {
        lock.lock()
        let socket = self.socket, names = self.names
        lock.unlock()
        guard !names.isEmpty else { return [:] }
        let live = ServerPane.holderPIDs(socket: socket)
        var pids: [String: Int32] = [:]
        for (zmx, server) in names { if let pid = live[server] { pids[zmx] = pid } }
        return pids
    }

    /// Types `text` into the pane's session. False for a name it does not
    /// own, or when the server does not answer within `timeout`.
    public func send(_ zmxName: String, text: String, timeout: TimeInterval?) -> Bool {
        guard let t = target(zmxName) else { return false }
        return ServerPane.send(socket: t.socket, name: t.name, data: Data(text.utf8), timeout: timeout ?? 10)
    }

    /// The session's screen and scrollback, as text or VT sequences (nil
    /// for a name it does not own or a session that does not answer).
    public func history(_ zmxName: String, vt: Bool, timeout: TimeInterval?) -> Data? {
        guard let t = target(zmxName),
              let text = try? ServerPane.capture(socket: t.socket, name: t.name, vt: vt, timeout: timeout)
        else { return nil }
        return Data(text.utf8)
    }

    /// Ends these panes' sessions in the background; names it does not
    /// own are ignored.
    public func kill(_ zmxNames: [String]) {
        let targets = zmxNames.compactMap(target)
        guard let socket = targets.first?.socket else { return }
        DispatchQueue.global(qos: .utility).async {
            ServerPane.kill(socket: socket, names: targets.map(\.name))
        }
    }

    /// Closed panes: ends their sessions now (blocking; call off main) and
    /// forgets their names. The caller stops a Codex in them first, which
    /// needs the route. Names it does not own are ignored.
    public func end(_ zmxNames: [String]) {
        let targets = zmxNames.compactMap(target)
        guard let socket = targets.first?.socket else { return }
        ServerPane.kill(socket: socket, names: targets.map(\.name))
        forget(zmxNames: zmxNames)
    }

    /// Ends these panes' sessions and waits, up to `timeout`, until their
    /// holders are gone: a pane woken right after then gets a fresh session,
    /// never the one being ended.
    public func killAndWait(_ zmxNames: [String], timeout: TimeInterval) {
        let targets = zmxNames.compactMap(target)
        guard let socket = targets.first?.socket else { return }
        let deadline = Date().addingTimeInterval(timeout)
        let names = targets.map(\.name)
        let killer = DispatchQueue.global(qos: .userInitiated)
        // The kill itself may stall on a server that does not answer: the
        // wait below keeps to the deadline either way.
        killer.async { ServerPane.kill(socket: socket, names: names) }
        while Date() < deadline {
            let live = ServerPane.holderPIDs(socket: socket)
            if !names.contains(where: { live[$0] != nil }) { return }
            usleep(50_000)
        }
    }
}
