import Foundation

/// What a server pane's link feeds: the app's terminal (libghostty's
/// `InMemoryTerminalSession`), or a test's stand-in.
public protocol ServerPaneTerminal: AnyObject, Sendable {
    func receive(_ data: Data)
    func finish(exitCode: UInt32, runtimeMilliseconds: UInt64)
}

/// One server pane's connection: opens its session (created if missing, the
/// first time only) at the terminal's first size, feeds the terminal its output, and passes on
/// what is typed. The stream and `ended` are guarded by `lock`; the rest
/// lives on `queue`, where the terminal's callbacks and the stream's events
/// hop, so a stream is never closed from its own reader thread.
public final class ServerPaneLink: @unchecked Sendable {
    public let socket: String
    public let name: String
    private let cwd: String
    private let command: [String]
    private let env: [String: String]
    private let queue: DispatchQueue
    /// Set once, before the first `resized`.
    public var terminal: ServerPaneTerminal?

    private let lock = NSLock()
    private var stream: ServerStream?
    private var ended = false
    /// Bumped when `reclaim` lets go of a stream: what that stream still
    /// delivers (late output, its end) belongs to no one.
    private var streamGeneration = 0
    /// The holder's `attached` said `shared` (under `lock`).
    private var shared = false

    private var size: (cols: UInt16, rows: UInt16)?
    /// The pane is on screen (`setShown`).
    private var shown = true
    /// What the last attach told the holder: a change before its answer
    /// came back is sent once it has.
    private var attachShown = true
    private var pending: [Data] = []
    private var exited = false
    private var attachedOnce = false
    private var lastError: String?
    private var retries = 0
    /// Bumped by each open a resize starts, so the retry an earlier failure
    /// scheduled stops rather than run beside the new one.
    private var retryGeneration = 0
    private let started = Date()

    #if DEBUG
    /// Test seam: called on `queue` with each stream as it opens. Debug
    /// builds only (the tests).
    var onStreamOpened: ((ServerStream) -> Void)?
    /// Test seam: called on `queue` as each open is tried.
    var onOpenAttempt: (() -> Void)?
    #endif

    /// How often, and how many times, a failed open is tried again on its own
    /// (the server may still be starting); a resize tries again after that.
    /// Set before the first `resized` (tests shorten them).
    var retryDelay: TimeInterval = 2
    var retryLimit = 30
    /// Whether `zetty-server` is on, asked on the link's queue when an open
    /// fails: with it off nothing runs the server, and the pane says so.
    public var serverEnabled: @Sendable () -> Bool = { true }
    /// Typed input held while the session first opens, at most this much.
    private static let pendingLimit = 64 * 1024

    public init(socket: String, name: String, cwd: String, command: [String] = [], env: [String: String]) {
        self.socket = socket
        self.name = name
        self.cwd = cwd
        self.command = command
        self.env = env
        queue = DispatchQueue(label: "co.webteractive.zetty.server-pane.\(name)")
    }

    /// Typed into the pane (the terminal's write callback).
    public func input(_ data: Data) {
        queue.async { [self] in
            if let open = current() {
                open.input(data)
            } else if !isEnded, lastError == nil,
                      pending.reduce(0, { $0 + $1.count }) + data.count <= Self.pendingLimit {
                // Held only until the first open: what is typed at a pane
                // that cannot reach its server is dropped, never run later.
                pending.append(data)
            }
        }
    }

    /// The terminal's size changed; the first real size opens the session.
    public func resized(cols: UInt16, rows: UInt16) {
        queue.async { [self] in
            guard cols > 0, rows > 0 else { return }
            size = (cols, rows)
            if let open = current() {
                open.resize(cols: cols, rows: rows)
            } else {
                retries = 0
                retryGeneration += 1
                open()
            }
        }
    }

    /// Whether the pane is on screen. The session's holder sizes it to the
    /// smallest view shown, so a pane on a tab out of sight never shrinks
    /// it for another Mac's screen. Told to a holder that shares the size;
    /// every attach carries it.
    public func setShown(_ isShown: Bool) {
        queue.async { [self] in
            guard isShown != shown else { return }
            shown = isShown
            if sharesSize, let open = current() { open.visibility(shown: isShown) }
        }
    }

    /// The session's holder sizes it to the smallest view shown and repaints
    /// every view when that changes (`Attached.shared`), so no Mac has to
    /// take the size back from another.
    public var sharesSize: Bool {
        lock.lock(); defer { lock.unlock() }
        return shared
    }

    /// Stops feeding the terminal; with `kill`, ends the server session too.
    /// Never waits behind the pane's queue, where an input may be stuck on a
    /// program that is not reading: the kill goes first, from elsewhere.
    public func end(kill: Bool) {
        lock.lock()
        ended = true
        let open = stream
        stream = nil
        lock.unlock()
        let socket = socket, name = name
        DispatchQueue.global(qos: .userInitiated).async {
            if kill { ServerPane.kill(socket: socket, names: [name]) }
            open?.close()
        }
    }

    /// Attaches again at this pane's size, onto a clean screen. A holder
    /// that doesn't share the size (`sharesSize`, an older one) takes the
    /// size of the last attach or resize, so this takes it back from another
    /// client (another Mac's screen, `remote-machines.md`) and redraws what
    /// was drawn for that screen. Does nothing before the first open or once
    /// the pane has ended.
    public func reclaim() {
        queue.async { [self] in
            lock.lock()
            let old = stream
            if old != nil {
                stream = nil
                streamGeneration += 1
            }
            lock.unlock()
            guard let old else { return }
            DispatchQueue.global(qos: .userInitiated).async { old.close() }
            guard !isEnded, !exited else { return }
            retries = 0
            reattach()
        }
    }

    /// Bytes typed and held for the first open (tests).
    var pendingBytes: Int { queue.sync { pending.reduce(0) { $0 + $1.count } } }

    // MARK: - On `queue`

    private func current() -> ServerStream? {
        lock.lock(); defer { lock.unlock() }
        return stream
    }

    private var isEnded: Bool {
        lock.lock(); defer { lock.unlock() }
        return ended
    }

    private func open() {
        guard current() == nil, !isEnded, !exited, let size else { return }
        #if DEBUG
        onOpenAttempt?()
        #endif
        do {
            // Once attached, the pane only ever comes back to its session:
            // one that has ended (its "exited" lost with the connection, or
            // its holder killed) ends the pane, never starts a new shell.
            lock.lock()
            let generation = streamGeneration
            lock.unlock()
            let opened = try ServerPane.open(
                socket: socket, name: name, cwd: cwd, command: command, env: env,
                cols: size.cols, rows: size.rows, create: !attachedOnce, shown: shown
            ) { [weak self] event in self?.handle(event, generation: generation) }
            attachShown = shown
            lock.lock()
            if ended {
                lock.unlock()
                opened.close()
                return
            }
            stream = opened
            lock.unlock()
            #if DEBUG
            onStreamOpened?(opened)
            #endif
            attachedOnce = true
            lastError = nil
            for data in pending { opened.input(data) }
            pending.removeAll()
        } catch is ServerPaneGone {
            pending.removeAll()
            exited = true
            let runtime = UInt64(max(0, Date().timeIntervalSince(started)) * 1000)
            terminal?.finish(exitCode: 0, runtimeMilliseconds: runtime)
        } catch {
            pending.removeAll()
            let message = Self.unreachable(socket: socket, error: "\(error)", serverEnabled: serverEnabled())
            // The first failure retries quietly: a server restarting as the
            // app updates is down for a moment.
            if retries > 0, message != lastError {
                lastError = message
                say(message)
            }
            guard retries < retryLimit else {
                say("Stopped trying after \(retries + 1) attempts; resize the pane to try again.")
                return
            }
            retries += 1
            let generation = retryGeneration
            queue.asyncAfter(deadline: .now() + retryDelay) { [weak self] in
                guard let self, self.retryGeneration == generation else { return }
                self.open()
            }
        }
    }

    /// A dim line of the link's own in the pane.
    private func say(_ line: String) {
        terminal?.receive(Data("\r\n\u{1b}[2m\(line)\u{1b}[0m\r\n".utf8))
    }

    /// What an open that failed says: with `zetty-server` off, that the
    /// setting is (nothing runs the server); otherwise where and why.
    static func unreachable(socket: String, error: String, serverEnabled: Bool) -> String {
        serverEnabled
            ? "Zetty's server is not reachable at \(socket): \(error)"
            : "Zetty's own session server is off, and this pane runs on it: turn on "
                + "Settings → Sessions → Run Zetty's own session server to reach it (\(error))"
    }

    /// On the stream's reader thread: output goes straight to the terminal
    /// (its own queue keeps the order); the rest hops onto `queue`.
    private func handle(_ event: ServerEvent, generation: Int) {
        lock.lock()
        let stale = generation != streamGeneration
        lock.unlock()
        // A stream `reclaim` let go of: its output would land on the clean
        // screen, and its end would close the stream that replaced it.
        guard !stale else { return }
        switch event {
        case .output(let data):
            terminal?.receive(data)
        case .control(let json):
            guard let msg = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any]
            else { return }
            if msg["type"] as? String == "attached" {
                lock.lock()
                shared = msg["shared"] as? Bool ?? false
                lock.unlock()
                queue.async { [self] in
                    if sharesSize, shown != attachShown, let open = current() {
                        open.visibility(shown: shown)
                    }
                }
                return
            }
            guard msg["type"] as? String == "exited" else { return }
            let status = (msg["status"] as? Int).map { UInt32(truncatingIfNeeded: $0) } ?? 0
            queue.async { [self] in
                guard !exited else { return }
                exited = true
                // The real runtime: a short one with a failure status makes
                // Ghostty keep the pane open to show it, as for a local shell.
                let runtime = UInt64(max(0, Date().timeIntervalSince(started)) * 1000)
                terminal?.finish(exitCode: status, runtimeMilliseconds: runtime)
            }
        case .end:
            queue.async { [self] in
                lock.lock()
                guard generation == streamGeneration else { lock.unlock(); return }
                let lost = stream
                stream = nil
                lock.unlock()
                lost?.close()
                // The holder's connection broke while the session may live
                // on: attach again, onto a clean screen.
                guard !isEnded, !exited else { return }
                retries = 0
                queue.asyncAfter(deadline: .now() + 1) { [weak self] in self?.reattach() }
            }
        }
    }

    private func reattach() {
        guard current() == nil, !isEnded, !exited else { return }
        if attachedOnce { terminal?.receive(Data("\u{1b}[H\u{1b}[2J\u{1b}[3J".utf8)) }
        open()
    }
}
