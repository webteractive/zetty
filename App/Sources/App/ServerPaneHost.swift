import Foundation
import GhosttyTerminal
import ZettyCore
import ZettyServer

/// The terminals of panes on Zetty's own server (`Surface.onServer`): each is
/// libghostty's in-memory backend, fed by a `ServerStream` attached to the
/// pane's server session (`ServerPanes.sessionName`). The pane has no child
/// process of its own; its program runs under the server's holder, so it
/// outlives the app (zetty-server.md, "Server panes").
@MainActor
final class ServerPaneHost {
    let socket: String
    private var links: [UUID: ServerPaneLink] = [:]

    nonisolated init(socket: String) { self.socket = socket }

    /// Whether `id` is a server pane with a terminal in this run.
    func contains(_ id: UUID) -> Bool { links[id] != nil }

    /// The backend for a server pane's new terminal. The session is opened
    /// (created first if the server has none by that name) when libghostty
    /// reports the terminal's size, so the program starts at the pane's size.
    func backend(for id: UUID, cwd: String, env: [String: String]) -> TerminalSessionBackend {
        // A pane built again in this run (woken, rebuilt) gets a new link to
        // the same session; the old one only lets go of its stream.
        links[id]?.end(kill: false)
        let link = ServerPaneLink(socket: socket, name: ServerPanes.sessionName(for: id), cwd: cwd, env: env)
        links[id] = link
        return .inMemory(link.session)
    }

    /// Ends these panes' server sessions (closed, hibernated, or quit with
    /// their sessions); ids that are not server panes are ignored.
    func end(_ ids: [UUID]) {
        for id in ids { links.removeValue(forKey: id)?.end(kill: true) }
    }

    /// `end` for the panes a zmx-shaped plan names (`zetty-<8 hex>`), as
    /// hibernation's teardown hands them over.
    func end(zmxNames: [String]) {
        let names = Set(zmxNames)
        end(links.keys.filter { names.contains(SessionPersistence.sessionName(for: $0)) })
    }

    /// The pane's screen and scrollback; nil for a pane not on the server or
    /// a server that does not answer. Blocks for up to the library timeout.
    func capture(_ id: UUID, vt: Bool) -> String? {
        guard let link = links[id] else { return nil }
        return try? ServerPane.capture(socket: socket, name: link.name, vt: vt)
    }
}

/// One server pane's connection. Everything but `session` lives on `queue`:
/// the in-memory session's callbacks and the stream's events hop onto it, so
/// a stream is never closed from its own reader thread.
final class ServerPaneLink: @unchecked Sendable {
    let socket: String
    let name: String
    private let cwd: String
    private let env: [String: String]
    private let queue: DispatchQueue
    private(set) var session: InMemoryTerminalSession!

    private var stream: ServerStream?
    private var size: (cols: UInt16, rows: UInt16)?
    private var pending: [Data] = []
    private var ended = false
    private var exited = false
    private var attachedOnce = false
    private var lastError: String?
    private var retries = 0
    private let started = Date()

    /// How often, and how many times, a failed open is tried again on its own
    /// (the server may still be starting); a resize tries again after that.
    private static let retryDelay: TimeInterval = 2
    private static let retryLimit = 30
    /// Typed input held while the session opens, at most this much.
    private static let pendingLimit = 64 * 1024

    init(socket: String, name: String, cwd: String, env: [String: String]) {
        self.socket = socket
        self.name = name
        self.cwd = cwd
        self.env = env
        queue = DispatchQueue(label: "co.webteractive.zetty.server-pane.\(name)")
        session = InMemoryTerminalSession(
            write: { [weak self] data in self?.queue.async { self?.input(data) } },
            resize: { [weak self] viewport in
                self?.queue.async { self?.resized(cols: viewport.columns, rows: viewport.rows) }
            })
    }

    /// Stops feeding the terminal; with `kill`, ends the server session too.
    func end(kill: Bool) {
        queue.async { [self] in
            ended = true
            let open = stream
            stream = nil
            open?.close()
            if kill { ServerPane.kill(socket: socket, names: [name]) }
        }
    }

    // MARK: - On `queue`

    private func input(_ data: Data) {
        if let stream {
            stream.input(data)
        } else if !ended, pending.reduce(0, { $0 + $1.count }) + data.count <= Self.pendingLimit {
            pending.append(data)
        }
    }

    private func resized(cols: UInt16, rows: UInt16) {
        guard cols > 0, rows > 0 else { return }
        size = (cols, rows)
        if let stream {
            stream.resize(cols: cols, rows: rows)
        } else {
            retries = 0
            open()
        }
    }

    private func open() {
        guard stream == nil, !ended, !exited, let size else { return }
        do {
            let opened = try ServerPane.open(
                socket: socket, name: name, cwd: cwd, env: env, cols: size.cols, rows: size.rows
            ) { [weak self] event in self?.handle(event) }
            if attachedOnce {
                // The holder sends the whole screen on attach: draw it on a
                // clean one rather than over what the terminal still shows.
                session.receive(Data("\u{1b}[H\u{1b}[2J\u{1b}[3J".utf8))
            }
            stream = opened
            attachedOnce = true
            lastError = nil
            for data in pending { opened.input(data) }
            pending.removeAll()
        } catch {
            let message = "\(error)"
            if message != lastError {
                lastError = message
                session.receive(Data("\r\n\u{1b}[2mZetty's server is not reachable at \(socket): \(message)\u{1b}[0m\r\n".utf8))
            }
            guard retries < Self.retryLimit else { return }
            retries += 1
            queue.asyncAfter(deadline: .now() + Self.retryDelay) { [weak self] in self?.open() }
        }
    }

    /// On the stream's reader thread: output goes straight to the terminal
    /// (its own queue keeps the order); the rest hops onto `queue`.
    private func handle(_ event: ServerEvent) {
        switch event {
        case .output(let data):
            session.receive(data)
        case .control(let json):
            guard let msg = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
                  msg["type"] as? String == "exited"
            else { return }
            let status = (msg["status"] as? Int).map { UInt32(truncatingIfNeeded: $0) } ?? 0
            queue.async { [self] in
                guard !exited else { return }
                exited = true
                // The real runtime: a short one with a failure status makes
                // Ghostty keep the pane open to show it, as for a local shell.
                let runtime = UInt64(max(0, Date().timeIntervalSince(started)) * 1000)
                session.finish(exitCode: status, runtimeMilliseconds: runtime)
            }
        case .end:
            queue.async { [self] in
                let lost = stream
                stream = nil
                lost?.close()
                // The server went away (restarted, updated) while the session
                // lives on in its holder: attach again.
                guard !ended, !exited else { return }
                retries = 0
                queue.asyncAfter(deadline: .now() + 1) { [weak self] in self?.open() }
            }
        }
    }
}
