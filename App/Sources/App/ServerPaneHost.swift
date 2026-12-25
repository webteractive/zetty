import Foundation
import GhosttyTerminal
import ZettyCore
import ZettyServer

extension InMemoryTerminalSession: @retroactive ServerPaneTerminal {}

/// The terminals of panes on Zetty's own server (`Surface.onServer`): each is
/// libghostty's in-memory backend, fed by a `ServerPaneLink` attached to the
/// pane's server session (`ServerPanes.sessionName`). The pane has no child
/// process of its own; its program runs under the server's holder, so it
/// outlives the app (zetty-server.md, "Server panes").
@MainActor
final class ServerPaneHost {
    let socket: String
    /// Every server pane in the workspace, whether or not its terminal has
    /// been built in this run (panes spawn when first shown).
    private var known: Set<UUID> = []
    private var links: [UUID: ServerPaneLink] = [:]
    private var sessions: [UUID: InMemoryTerminalSession] = [:]
    /// `zetty-server`, which the links read from their own queues to say a
    /// pane cannot open because the setting is off.
    private let setting = ServerSetting()
    nonisolated var serverEnabled: Bool {
        get { setting.value }
        set { setting.value = newValue }
    }

    nonisolated init(socket: String) {
        self.socket = socket
        ZmxRunner.servers.configure(socket: socket)
    }

    /// Records server panes from the workspace (at launch).
    func register(_ ids: [UUID]) {
        known.formUnion(ids)
        for id in ids { route(id) }
    }

    /// Lets zmx's per-session callers (the probe, ⟳, handoffs, hibernate,
    /// the Sessions view) reach this pane's session (`ZmxRunner.servers`).
    private func route(_ id: UUID) {
        ZmxRunner.servers.register(zmxName: SessionPersistence.sessionName(for: id),
                                   serverName: ServerPanes.sessionName(for: id))
    }

    /// Whether `id` is a server pane.
    func contains(_ id: UUID) -> Bool { known.contains(id) }

    /// The backend for a server pane's new terminal. The session is opened
    /// (created first if the server has none by that name) when libghostty
    /// reports the terminal's size, so the program starts at the pane's size.
    func backend(for id: UUID, cwd: String, command: [String], env: [String: String]) -> TerminalSessionBackend {
        known.insert(id)
        route(id)
        // A pane built again in this run (woken, rebuilt) gets a new link to
        // the same session; the old one only lets go of its stream.
        links[id]?.end(kill: false)
        let link = ServerPaneLink(socket: socket, name: ServerPanes.sessionName(for: id), cwd: cwd,
                                  command: command, env: env)
        let session = InMemoryTerminalSession(
            write: { [weak link] data in link?.input(data) },
            resize: { [weak link] viewport in link?.resized(cols: viewport.columns, rows: viewport.rows) })
        link.terminal = session
        link.serverEnabled = { [setting] in setting.value }
        links[id] = link
        sessions[id] = session
        return .inMemory(session)
    }

    /// Ends these panes' server sessions (closed, hibernated, or quit with
    /// their sessions), built in this run or not; other ids are ignored.
    func end(_ ids: [UUID]) {
        var unlinked: [String] = []
        for id in ids where known.remove(id) != nil {
            ZmxRunner.servers.forget(zmxNames: [SessionPersistence.sessionName(for: id)])
            sessions[id] = nil
            if let link = links.removeValue(forKey: id) {
                link.end(kill: true)
            } else {
                unlinked.append(ServerPanes.sessionName(for: id))
            }
        }
        guard !unlinked.isEmpty else { return }
        let socket = socket
        DispatchQueue.global(qos: .userInitiated).async { ServerPane.kill(socket: socket, names: unlinked) }
    }

    /// Panes closed while zmx is in reach: each terminal lets go of its
    /// stream, and the session is left to `ZmxRunner.kill`, which stops a
    /// Codex in it through the route, ends it and forgets the route.
    func release(_ ids: [UUID]) {
        for id in ids where known.remove(id) != nil {
            sessions[id] = nil
            links.removeValue(forKey: id)?.end(kill: false)
        }
    }

    /// Hibernation, before its teardown (`ZmxRunner.endSessions`, which ends
    /// these sessions through the route and waits for them): each pane's
    /// terminal lets go of its stream, so a session ending under it is never
    /// reopened.
    func detach(zmxNames: [String]) {
        for id in ServerPanes.panes(named: zmxNames, among: known) {
            links.removeValue(forKey: id)?.end(kill: false)
            sessions[id] = nil
        }
    }

    /// Hibernation, once its teardown is done: these panes are no longer
    /// server panes of this run (a wake registers them again).
    func forget(zmxNames: [String]) {
        let ids = ServerPanes.panes(named: zmxNames, among: known)
        known.subtract(ids)
        ZmxRunner.servers.forget(zmxNames: ids.map(SessionPersistence.sessionName(for:)))
    }

    /// Takes server session `name`'s size back for its pane here and redraws
    /// it (`ServerPaneLink.reclaim`), once another Mac's screen let go of it
    /// or the user came back to it here. Nothing for a pane not built.
    func reclaim(session name: String) {
        guard let id = known.first(where: { ServerPanes.sessionName(for: $0) == name }) else { return }
        links[id]?.reclaim()
    }

    /// Whether server session `name`'s holder sizes it to the smallest view
    /// shown, as its pane here last heard. False for a pane not built.
    func sharesSize(session name: String) -> Bool {
        guard let id = known.first(where: { ServerPanes.sessionName(for: $0) == name }) else { return false }
        return links[id]?.sharesSize ?? false
    }

    /// Tells each built pane's link whether it is on screen: the session is
    /// sized to the smallest view shown (`ServerPaneLink.setShown`). Cheap to
    /// repeat: a link sends only a change.
    func setShown(_ isShown: (UUID) -> Bool) {
        for (id, link) in links { link.setShown(isShown(id)) }
    }

    /// The pane's visible screen, read from its own terminal: no server call,
    /// so copy mode and path hover can ask on main.
    func viewportText(_ id: UUID) -> String? {
        sessions[id]?.readViewportText()
    }
}

/// A flag set on main and read from any thread.
private final class ServerSetting: @unchecked Sendable {
    private let lock = NSLock()
    private var on = true
    var value: Bool {
        get { lock.lock(); defer { lock.unlock() }; return on }
        set { lock.lock(); on = newValue; lock.unlock() }
    }
}
