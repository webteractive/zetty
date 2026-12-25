import Darwin
import Foundation
import ZettyCore

/// How the serving Mac runs one remote pane: the process to put on a pty, and
/// the zmx session it attaches to.
struct RemoteAttachPlan {
    let executable: String
    let arguments: [String]
    let environment: [String: String]
    /// `zetty-<id>`, handed back in `detached(session:wasDriving:)`.
    let session: String
    /// The same run with the full scrollback first, for a repaint
    /// (`RemoteSizeHandoff`).
    let repaintArguments: [String]
    /// A server pane's attach, not zmx's: visibility goes into it, and a
    /// holder that shares the size says so (`ServedViewSizing`). An older
    /// holder takes the size of its last attach or resize, not of whoever
    /// typed last: the attach takes the size, and taking it over later
    /// resizes the attach (SIGWINCH).
    var sizeByResize = false
}

/// Why a pane can't be opened, in plain words for the other Mac's pane.
struct RemoteAttachRefusal: Error {
    let message: String
}

/// The serving Zetty's side of a terminal connection. Both methods may be
/// called on any queue and must not block it.
protocol RemoteTerminalHosting: AnyObject {
    /// Makes the pane live (without moving this Mac's screen) and says what to
    /// run. Never creates a zmx session.
    func plan(for request: RemoteAttachRequest,
              completion: @escaping (Result<RemoteAttachPlan, RemoteAttachRefusal>) -> Void)
    /// A remote client typed into `session` (or resized it) while this Mac
    /// drove its size, so this Mac's own view of it is drawn for the wrong
    /// size until it takes the size back.
    func remoteTookSize(session: String)
    /// A remote client let go of `session`. `wasDriving`: it had the size.
    func detached(session: String, wasDriving: Bool)
}

/// Serves this Mac's workspace to the user's other Macs on the tailnet.
///
/// Listens only through Zetty's own Tailscale node (`Tailnet`): nothing binds
/// this Mac's interfaces. Every connection is checked with the node's whois
/// and `PeerAdmission` before anything is read from it. A connection's hello decides what it is: a
/// workspace feed (hellos and snapshots; anything the client sends after its
/// hello is ignored), or, with `attach`, one pane's terminal, piped through a
/// pty the server runs (`PaneStream`).
///
/// The public methods are called from main. All socket work happens on one
/// serial queue.
final class RemoteServer {
    private let machineName: String
    private let zettyVersion: String
    private let machineID: String
    /// Who "ip:port" is, from the node. Blocks, so it never runs on `queue`.
    private let whois: (String) -> TailscaleNode?
    private let terminalHost: RemoteTerminalHosting?
    /// Runs a `zetty remote run` command as this Mac's own control socket
    /// would, and calls back with its answer (on any queue). Nil: commands
    /// are answered "isn't set up to take commands".
    private let controlHost: ((ControlRequest, @escaping (ControlResponse) -> Void) -> Void)?
    private let queue = DispatchQueue(label: "co.webteractive.zetty.remote-server")
    /// `whois` asks the node and can take a while, so it never runs on `queue`.
    private let whoisQueue = DispatchQueue(label: "co.webteractive.zetty.remote-server.whois",
                                           qos: .utility, attributes: .concurrent)

    // Everything below is confined to `queue`.
    private var me: TailscaleNode?
    private var listener: TailnetListener?
    /// Set by `stop`: a connection the accept thread hands over afterwards is
    /// closed, never kept (its sources would never be resumed).
    private var stopped = false
    private var connections: [ObjectIdentifier: Connection] = [:]
    private var latestFrame: Data?
    /// Re-sends `latestFrame` to feeds that have been quiet for
    /// `FeedLiveness.resendInterval` (`RemoteFeature.feedHeartbeat`). Runs
    /// while listening.
    private var heartbeat: DispatchSourceTimer?
    /// The relay connection whose screen drives each session's size. A
    /// session missing here is driven by this Mac.
    private var drivers: [String: ObjectIdentifier] = [:]

    /// The sessions a relay is attached to, copied out of `connections` for
    /// `isServing`, which any thread may call. Guarded by `servedLock`.
    private let servedLock = NSLock()
    private var servedSessions: Set<String> = []

    /// More pending snapshots than this means the peer isn't reading. Drop it
    /// rather than buffer without bound.
    /// Terminal connections are exempt: they pause the pane's output instead.
    private static let maxPendingFrames = 8
    /// Every open remote pane is its own connection.
    private static let maxConnections = 64
    /// A terminal connection stops reading its pty above this many queued
    /// bytes, and starts again below `resumeBelow`. Nothing is dropped.
    private static let pauseAbove = 512 * 1024
    private static let resumeBelow = 128 * 1024

    /// With no `terminalHost`, every attach is refused.
    init(machineName: String, zettyVersion: String, machineID: String, terminalHost: RemoteTerminalHosting? = nil,
         controlHost: ((ControlRequest, @escaping (ControlResponse) -> Void) -> Void)? = nil,
         whois: @escaping (String) -> TailscaleNode?) {
        self.machineName = machineName
        self.zettyVersion = zettyVersion
        self.machineID = machineID
        self.terminalHost = terminalHost
        self.controlHost = controlHost
        self.whois = whois
    }

    /// Listens on `RemoteProtocol.port` through `tailnet` while its node is
    /// `me`; nil stops listening and drops every connection. Called again
    /// with a new `me` (the node signed in again), it keeps the listener.
    func listen(on tailnet: Tailnet?, me: TailscaleNode?) {
        queue.async { [self] in
            self.me = me
            guard let tailnet, me != nil else {
                listener?.close()
                listener = nil
                stopHeartbeat()
                closeAllConnections()
                return
            }
            guard listener == nil else { return }
            listener = tailnet.listen(port: RemoteProtocol.port) { [weak self] fd, remote in
                guard let self else { Darwin.close(fd); return }
                self.queue.async { self.accepted(fd, remote: remote) }
            }
            startHeartbeat()
        }
    }

    /// Stores the latest snapshot and sends it to every streaming peer.
    func publish(_ snapshot: StatusSnapshot) {
        queue.async { [self] in
            guard let frame = try? RemoteFrame.encode(.snapshot(snapshot)) else { return }
            latestFrame = frame
            for connection in connections.values where connection.phase == .streaming {
                send(frame, on: connection)
            }
        }
    }

    /// Returns once the listener is closed, so a server started right after
    /// (serving switched off and on) can listen on the same port.
    func stop() {
        queue.sync { [self] in
            stopped = true
            listener?.close()
            listener = nil
            stopHeartbeat()
            closeAllConnections()
            latestFrame = nil
        }
    }

    // MARK: - Connections

    /// `remote` is the peer's "ip:port" as the node saw it.
    private func accepted(_ fd: Int32, remote: String) {
        // Each connection costs a whois, so a peer that opens connections in
        // a loop can't make this Mac do unbounded work.
        guard !stopped, connections.count < Self.maxConnections, Socket.setNonBlocking(fd) else {
            Darwin.close(fd)
            return
        }
        RemoteProtocol.configureLink(fd)
        let ip = Socket.host(of: remote)
        let connection = Connection(fd: fd, queue: queue)
        connections[ObjectIdentifier(connection)] = connection
        connection.onReadable = { [weak self, weak connection] in
            guard let self, let connection else { return }
            self.readAvailable(on: connection)
        }
        connection.onClosed = { [weak self, weak connection] in
            guard let self, let connection else { return }
            self.connections[ObjectIdentifier(connection)] = nil
            // The relay let go (or the pane ended): end its pty child, then
            // tell the host, which may need to restore this Mac's own size.
            if let stream = connection.stream {
                connection.stream = nil
                let wasDriving = self.drivers[stream.session] == ObjectIdentifier(connection)
                if wasDriving { self.drivers[stream.session] = nil }
                let host = self.terminalHost
                stream.stop { host?.detached(session: stream.session, wasDriving: wasDriving) }
                self.publishServedSessions()
            }
        }
        whoisQueue.async { [weak self] in
            guard let self else { return }
            let peer = self.whois(remote)
            self.queue.async { self.admit(connection, peer: peer, ip: ip) }
        }
    }

    private func admit(_ connection: Connection, peer: TailscaleNode?, ip: String) {
        guard connection.phase == .admitting, let me else {
            ZettyLog.remote.log("server: dropped \(ip) before admission (\(connection.phase))")
            connection.close()
            return
        }
        if case .refuse(let reason) = PeerAdmission.decide(me: me, peer: peer) {
            ZettyLog.remote.log("server: refused \(ip): \(reason.message(machine: peer?.hostName ?? ip))")
            if let frame = try? RemoteFrame.encode(.refused(reason.message(machine: peer?.hostName ?? ip))) {
                connection.closeAfterFlush = true
                send(frame, on: connection)
            } else {
                connection.close()
            }
            return
        }
        connection.peerName = peer?.hostName ?? ip
        let hello = RemoteHello(machine: machineName, zettyVersion: zettyVersion,
                                protocolVersion: RemoteProtocol.version, machineID: machineID,
                                features: RemoteFeature.all)
        guard let frame = try? RemoteFrame.encode(.hello(hello)) else { connection.close(); return }
        connection.phase = .awaitingHello
        send(frame, on: connection)
        connection.startReading()
        queue.asyncAfter(deadline: .now() + RemoteProtocol.helloTimeout) { [weak connection] in
            guard let connection, connection.phase == .awaitingHello else { return }
            connection.close()
        }
    }

    private func readAvailable(on connection: Connection) {
        guard let bytes = connection.readChunk() else {
            if connection.phase == .awaitingHello { ZettyLog.remote.log("server: a peer left before its hello") }
            connection.close()
            return
        }
        switch connection.phase {
        case .terminal:
            guard let frames = try? connection.terminalDecoder.push(bytes) else { connection.close(); return }
            for frame in frames {
                switch frame {
                case .data(let input):
                    let (write, takesSize) = connection.sizing.input(input)
                    if let write { connection.stream?.write(write) }
                    if takesSize { tookSize(connection) }
                case .resize(let rows, let cols):
                    connection.size = (rows, cols)
                    connection.stream?.pty.resize(rows: rows, cols: cols)
                    // zmx applies it when no client has typed since the
                    // last typist left, so this screen may now drive.
                    if connection.sizing.takesSizeOnResize { tookSize(connection) }
                case .repaint:
                    if connection.sizing.repaints { repaint(connection) }
                case .visibility(let shown):
                    // Written into a server pane's attach, which tells its
                    // holder (`zetty-rs session attach`).
                    if let marker = connection.sizing.visibility(shown: shown) { connection.stream?.write(marker) }
                case .ended, .sizeMoved:
                    break // only the server sends these
                }
            }
        case .attaching:
            // A relay waits for `attached` before it sends anything.
            if !bytes.isEmpty { connection.close() }
        case .awaitingCommand:
            takeCommand(bytes, on: connection)
        case .commanding:
            // One command per connection; the asker sends nothing more.
            if !bytes.isEmpty { connection.close() }
        case .awaitingHello:
            // One message only: a relay's hello may be all there is for now,
            // and nothing after it is JSON once it is attached.
            let messages: [RemoteMessage]
            do { messages = try connection.decoder.push(bytes, stopAfter: 1) } catch { connection.close(); return }
            guard let message = messages.first else { return }
            guard case .hello(let theirs) = message else { connection.close(); return }
            guard theirs.protocolVersion == RemoteProtocol.version else {
                // Kept open so their side can say "needs update" rather
                // than "offline"; it just never gets a snapshot.
                connection.phase = .mismatched
                return
            }
            // Admission already vouched for the peer: another of this user's
            // Zettys, through its own node (`PeerAdmission`).
            if let request = theirs.attach {
                beginAttach(request, on: connection)
                return
            }
            if theirs.command == true {
                connection.peerVersion = theirs.zettyVersion
                beginCommand(on: connection)
                return
            }
            connection.phase = .streaming
            if let latestFrame { send(latestFrame, on: connection) }
            // Whatever followed the hello is checked like any later bytes.
            do { _ = try connection.decoder.push(Data()) } catch { connection.close() }
        default:
            do { _ = try connection.decoder.push(bytes) } catch { connection.close() }
        }
    }

    // MARK: - Command connections (zetty remote run)

    /// A command hello: the command itself is the next frame, within the
    /// hello timeout. It may already be buffered behind the hello.
    private func beginCommand(on connection: Connection) {
        guard controlHost != nil else {
            Self.logCommand(peer: connection.peerName, verb: nil, response: .error("not set up"))
            refuse(connection, "\(machineName) isn't set up to take commands")
            return
        }
        connection.phase = .awaitingCommand
        queue.asyncAfter(deadline: .now() + RemoteProtocol.helloTimeout) { [weak connection] in
            guard let connection, connection.phase == .awaitingCommand else { return }
            connection.close()
        }
        takeCommand(Data(), on: connection)
    }

    /// Reads the command strictly (`RemoteCommandDecoding`), applies
    /// `RemoteRunPolicy` against this Mac's home, and runs it through the
    /// control socket's own handler. Anything refused is answered and runs
    /// nothing.
    private func takeCommand(_ bytes: Data, on connection: Connection) {
        let messages: [RemoteMessage]
        do { messages = try connection.decoder.push(bytes, stopAfter: 1) } catch { connection.close(); return }
        guard let message = messages.first else { return }
        guard case .command(let json) = message, let controlHost else { connection.close(); return }
        connection.phase = .commanding
        let request: ControlRequest
        switch RemoteCommandDecoding.decode(json, machine: machineName, zettyVersion: zettyVersion,
                                            askerVersion: connection.peerVersion)
            .flatMap({ RemoteRunPolicy.prepare($0, home: NSHomeDirectory(), machine: self.machineName) }) {
        case .success(let prepared): request = prepared
        case .failure(let refusal):
            // `refused`, not a result: nothing ran, and the asker says so
            // (RemoteCommandExchange's contract with this server).
            Self.logCommand(peer: connection.peerName, verb: nil, response: .error(refusal.message))
            refuse(connection, refusal.message)
            return
        }
        let verb = RemoteRunPolicy.verb(of: request)
        let peer = connection.peerName
        controlHost(request) { [weak self, weak connection] response in
            // Logged before anything else: the command ran even when the
            // peer has gone (its timeout, a drop, a quit), and this line is
            // the only record this Mac keeps of it.
            Self.logCommand(peer: peer, verb: verb, response: response)
            self?.queue.async {
                guard let self, let connection else { return }
                self.answer(response, on: connection)
            }
        }
    }

    /// The verb and outcome only: a command's arguments can be private.
    private static func logCommand(peer: String, verb: String?, response: ControlResponse) {
        var outcome = "ok"
        if case .error = response { outcome = "error" }
        ZettyLog.remote.log("server: \(peer) ran \(verb ?? "a refused command"): \(outcome)")
    }

    /// Sends the command's answer and closes once it is written.
    private func answer(_ response: ControlResponse, on connection: Connection) {
        guard connection.phase != .closed else { return }
        guard var frame = try? RemoteFrame.encode(.controlResult(response)) else { connection.close(); return }
        if frame.count > RemoteProtocol.maxFrameBytes + 4 {
            let megabytes = (Double(frame.count) / 1_048_576 * 10).rounded() / 10
            let tooLarge = ControlResponse.error("the answer from \(machineName) is too large to send "
                                                 + "(\(megabytes) MB); for capture, pass --lines")
            guard let small = try? RemoteFrame.encode(.controlResult(tooLarge)) else { connection.close(); return }
            frame = small
        }
        connection.closeAfterFlush = true
        connection.enqueue(frame)
    }

    // MARK: - Terminal connections

    private func beginAttach(_ request: RemoteAttachRequest, on connection: Connection) {
        guard request.isValidPane else { refuse(connection, "that isn't a pane id"); return }
        guard let terminalHost else { refuse(connection, "\(machineName) isn't set up to open panes"); return }
        connection.phase = .attaching
        terminalHost.plan(for: request) { [weak self, weak connection] result in
            self?.queue.async {
                guard let self, let connection else { return }
                self.planned(result, request: request, on: connection)
            }
        }
    }

    private func planned(_ result: Result<RemoteAttachPlan, RemoteAttachRefusal>,
                         request: RemoteAttachRequest, on connection: Connection) {
        // The relay may have gone while the host was planning.
        guard connection.phase == .attaching else { return }
        let plan: RemoteAttachPlan
        switch result {
        case .failure(let refusal):
            refuse(connection, refusal.message)
            return
        case .success(let success):
            plan = success
        }
        guard let pty = try? PTYProcess.spawn(executable: plan.executable, arguments: plan.arguments,
                                              environment: plan.environment,
                                              rows: max(request.rows, 1), cols: max(request.cols, 1)),
              let attached = try? RemoteFrame.encode(.attached) else {
            refuse(connection, "couldn't start that pane on \(machineName)")
            return
        }
        connection.plan = plan
        connection.sizing = ServedViewSizing(sizeByResize: plan.sizeByResize)
        connection.size = (max(request.rows, 1), max(request.cols, 1))
        connection.enqueue(attached)
        connection.terminalDecoder = TerminalFrameDecoder(seed: connection.decoder.takeRemainder())
        connection.phase = .terminal
        start(PaneStream(pty: pty, session: plan.session, queue: queue), on: connection)
        // Its attach just resized the session to this screen.
        if plan.sizeByResize { tookSize(connection) }
    }

    /// Pipes `stream` to the relay on `connection`.
    private func start(_ stream: PaneStream, on connection: Connection) {
        connection.stream = stream
        stream.onOutput = { [weak connection, weak stream] output in
            guard let connection, let stream else { return }
            let output = connection.sizing.output(output)
            guard !output.isEmpty else { return }
            connection.enqueue(TerminalFrame.data(output).encode())
            if connection.pendingBytes > Self.pauseAbove { stream.pauseOutput() }
        }
        stream.onEnded = { [weak self, weak connection] in
            guard let self, let connection, connection.phase == .terminal else { return }
            connection.closeAfterFlush = true
            connection.enqueue(TerminalFrame.ended("that pane closed on \(self.machineName)").encode())
        }
        connection.onFlushed = { [weak connection] in
            guard let connection, connection.pendingBytes < Self.resumeBelow else { return }
            connection.stream?.resumeOutput()
        }
        stream.start()
        publishServedSessions()
    }

    /// Whether another Mac shows `session` right now. Any thread: read from a
    /// copy kept under a lock, never by waiting on `queue` (main must not
    /// wait on the server; see `stop`).
    func isServing(session: String) -> Bool {
        servedLock.lock(); defer { servedLock.unlock() }
        return servedSessions.contains(session)
    }

    /// Copies the sessions with a relay attached for `isServing`. On `queue`.
    private func publishServedSessions() {
        let sessions = Set(connections.values.compactMap { $0.stream?.session })
        servedLock.lock()
        servedSessions = sessions
        servedLock.unlock()
    }

    // MARK: - Who drives the size

    /// The relay on `connection` typed or resized: its screen may drive the
    /// session's size now. Every other screen showing it is told.
    private func tookSize(_ connection: Connection) {
        guard let session = connection.stream?.session else { return }
        let id = ObjectIdentifier(connection)
        let previous = drivers[session]
        guard previous != id else { return }
        drivers[session] = id
        // Typing moves nothing there: the attach sends its size again.
        if connection.plan?.sizeByResize == true, let pid = connection.stream?.pty.pid {
            kill(pid, SIGWINCH)
        }
        tellRelays(of: session, except: connection)
        if previous == nil { terminalHost?.remoteTookSize(session: session) }
    }

    /// This Mac's own pane took `session`'s size back
    /// (`RemoteSizeHandoffController`). Called from main.
    func localTookSize(session: String) {
        queue.async { [self] in
            guard drivers.removeValue(forKey: session) != nil else { return }
            tellRelays(of: session, except: nil)
        }
    }

    private func tellRelays(of session: String, except: Connection?) {
        let frame = TerminalFrame.sizeMoved.encode()
        for other in connections.values where other !== except && other.phase == .terminal
            && other.stream?.session == session {
            other.enqueue(frame)
        }
    }

    /// The relay took the size and its program has redrawn: restart its
    /// attach with the scrollback replay, after clearing its screen, so it
    /// shows zmx's own copy at its size instead of what was drawn for
    /// another. The old attach goes without `detached`, which would hand
    /// the size back to this Mac. At most one a second per connection.
    private func repaint(_ connection: Connection) {
        guard connection.phase == .terminal, let old = connection.stream, let plan = connection.plan else { return }
        let now = Date()
        if let last = connection.lastRepaint, now.timeIntervalSince(last) < 1 { return }
        connection.lastRepaint = now
        old.onOutput = nil
        old.onEnded = nil
        connection.stream = nil
        old.stop {}
        guard let pty = try? PTYProcess.spawn(executable: plan.executable, arguments: plan.repaintArguments,
                                              environment: plan.environment,
                                              rows: connection.size.rows, cols: connection.size.cols) else {
            connection.closeAfterFlush = true
            connection.enqueue(TerminalFrame.ended("couldn't repaint that pane on \(machineName)").encode())
            return
        }
        // The repaint arguments clear the screen themselves, once the replay
        // is in hand; clearing here left the pane blank while zmx answered.
        start(PaneStream(pty: pty, session: plan.session, queue: queue), on: connection)
    }

    /// Sends a plain-words refusal, then closes once it is written.
    private func refuse(_ connection: Connection, _ reason: String) {
        guard let frame = try? RemoteFrame.encode(.refused(reason)) else { connection.close(); return }
        connection.closeAfterFlush = true
        connection.enqueue(frame)
    }

    private func send(_ frame: Data, on connection: Connection) {
        guard connection.pendingFrames < Self.maxPendingFrames else { connection.close(); return }
        connection.lastSent = Date()
        connection.enqueue(frame)
    }

    // MARK: - Heartbeat

    private func startHeartbeat() {
        guard heartbeat == nil else { return }
        let timer = DispatchSource.makeTimerSource(queue: queue)
        let check = FeedLiveness.resendInterval / 3
        timer.schedule(deadline: .now() + check, repeating: check, leeway: .seconds(1))
        timer.setEventHandler { [weak self] in self?.resendToQuietFeeds() }
        heartbeat = timer
        timer.resume()
    }

    private func stopHeartbeat() {
        heartbeat?.cancel()
        heartbeat = nil
    }

    /// A feed whose viewer is gone fills its outbox with these and is
    /// dropped by `send`, like any reader that stopped reading.
    private func resendToQuietFeeds() {
        guard let latestFrame else { return }
        let now = Date()
        for connection in connections.values
        where connection.phase == .streaming && FeedLiveness.resendIsDue(lastSent: connection.lastSent, now: now) {
            send(latestFrame, on: connection)
        }
    }

    private func closeAllConnections() {
        for connection in connections.values { connection.close() }
        connections.removeAll()
        publishServedSessions()
    }
}

// MARK: - Connection

private final class Connection {
    enum Phase {
        case admitting, awaitingHello, streaming, mismatched, attaching, terminal
        /// `remote run`: hello received, waiting for the command frame.
        case awaitingCommand
        /// `remote run`: the command is running; only its answer goes out.
        case commanding
        case closed
    }

    let fd: Int32
    var phase = Phase.admitting
    var decoder = RemoteFrameDecoder()
    /// Takes over from `decoder` once a terminal connection is attached.
    var terminalDecoder = TerminalFrameDecoder()
    /// The pane's pty, on a terminal connection.
    var stream: PaneStream?
    /// What runs on the pty, kept for a repaint.
    var plan: RemoteAttachPlan?
    /// Whether this view takes the session's size over, or its holder sizes
    /// the session to the smallest view shown.
    var sizing = ServedViewSizing(sizeByResize: false)
    /// The relay's window, as last sent.
    var size: (rows: UInt16, cols: UInt16) = (24, 80)
    var lastRepaint: Date?
    /// When a frame was last queued here, for the feed heartbeat.
    var lastSent = Date()
    /// After each write, so a paused pane can resume.
    var onFlushed: (() -> Void)?
    /// Close once everything queued has been written (a refusal).
    var closeAfterFlush = false
    /// The peer's Tailscale host name (or address), for the log.
    var peerName = ""
    /// A command connection's asking Zetty version, from its hello.
    var peerVersion: String?
    var onReadable: (() -> Void)?
    var onClosed: (() -> Void)?

    private let readSource: DispatchSourceRead
    private let writeSource: DispatchSourceWrite
    private var readResumed = false
    private var writeResumed = false
    private var outbox: [Data] = []
    /// Bytes of `outbox[0]` already written.
    private var written = 0
    private var queued = 0

    var pendingFrames: Int { outbox.count }
    /// Bytes queued and not yet written.
    var pendingBytes: Int { queued }

    init(fd: Int32, queue: DispatchQueue) {
        self.fd = fd
        readSource = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
        writeSource = DispatchSource.makeWriteSource(fileDescriptor: fd, queue: queue)
        // Both sources watch the fd, so it closes only after both cancel.
        let cancelled = DispatchGroup()
        cancelled.enter()
        cancelled.enter()
        readSource.setCancelHandler { cancelled.leave() }
        writeSource.setCancelHandler { cancelled.leave() }
        cancelled.notify(queue: queue) { Darwin.close(fd) }
        readSource.setEventHandler { [weak self] in self?.onReadable?() }
        writeSource.setEventHandler { [weak self] in self?.flush() }
    }

    func startReading() {
        guard !readResumed, phase != .closed else { return }
        readResumed = true
        readSource.resume()
    }

    /// Up to 64 KB, or nil at EOF or on a read error.
    func readChunk() -> Data? {
        var buffer = [UInt8](repeating: 0, count: 65_536)
        let count = read(fd, &buffer, buffer.count)
        if count > 0 { return Data(buffer[0..<count]) }
        if count < 0, errno == EAGAIN || errno == EINTR { return Data() }
        return nil
    }

    func enqueue(_ frame: Data) {
        guard phase != .closed else { return }
        outbox.append(frame)
        queued += frame.count
        flush()
    }

    private func flush() {
        while let head = outbox.first {
            let result = head.withUnsafeBytes { bytes -> Int in
                guard let base = bytes.baseAddress else { return 0 }
                return write(fd, base + written, head.count - written)
            }
            if result < 0 {
                if errno == EAGAIN || errno == EINTR { break }
                close()
                return
            }
            written += result
            queued -= result
            if written == head.count {
                outbox.removeFirst()
                written = 0
            }
        }
        if outbox.isEmpty {
            if writeResumed { writeSource.suspend(); writeResumed = false }
            if closeAfterFlush { close(); return }
        } else if !writeResumed {
            writeResumed = true
            writeSource.resume()
        }
        onFlushed?()
    }

    func close() {
        guard phase != .closed else { return }
        phase = .closed
        outbox.removeAll()
        queued = 0
        onFlushed = nil
        // A suspended source never runs its cancel handler, so resume first.
        if !readResumed { readResumed = true; readSource.resume() }
        if !writeResumed { writeResumed = true; writeSource.resume() }
        readSource.cancel()
        writeSource.cancel()
        onClosed?()
    }
}

// MARK: - Pane stream

/// One remote pane's pty on the serving side: its output goes to the
/// connection, the relay's input comes back. All on the server's queue.
private final class PaneStream {
    let pty: PTYProcess
    let session: String
    var onOutput: ((Data) -> Void)?
    var onEnded: (() -> Void)?

    private let readSource: DispatchSourceRead
    private let writeSource: DispatchSourceWrite
    private let cancelled = DispatchGroup()
    private var reading = false
    private var writing = false
    private var stopped = false
    private var inbox = Data()

    init(pty: PTYProcess, session: String, queue: DispatchQueue) {
        self.pty = pty
        self.session = session
        readSource = DispatchSource.makeReadSource(fileDescriptor: pty.masterFD, queue: queue)
        writeSource = DispatchSource.makeWriteSource(fileDescriptor: pty.masterFD, queue: queue)
        cancelled.enter()
        cancelled.enter()
        readSource.setCancelHandler { [cancelled] in cancelled.leave() }
        writeSource.setCancelHandler { [cancelled] in cancelled.leave() }
        readSource.setEventHandler { [weak self] in self?.readOutput() }
        writeSource.setEventHandler { [weak self] in self?.flushInput() }
    }

    func start() { resumeOutput() }

    func pauseOutput() {
        guard reading, !stopped else { return }
        reading = false
        readSource.suspend()
    }

    func resumeOutput() {
        guard !reading, !stopped else { return }
        reading = true
        readSource.resume()
    }

    func write(_ input: Data) {
        guard !stopped else { return }
        inbox.append(input)
        flushInput()
    }

    /// Cancels both sources, then ends the child (which closes the master)
    /// off the queue, since that can take a second. `then` runs after.
    func stop(then: @escaping () -> Void) {
        guard !stopped else { return }
        stopped = true
        inbox = Data()
        // A suspended source never runs its cancel handler.
        if !reading { reading = true; readSource.resume() }
        if !writing { writing = true; writeSource.resume() }
        readSource.cancel()
        writeSource.cancel()
        let pty = self.pty
        cancelled.notify(queue: .global(qos: .utility)) {
            pty.terminate()
            then()
        }
    }

    private func readOutput() {
        guard !stopped else { return }
        var buffer = [UInt8](repeating: 0, count: 65_536)
        let count = read(pty.masterFD, &buffer, buffer.count)
        if count > 0 {
            onOutput?(Data(buffer[0 ..< count]))
        } else if count == 0 || (errno != EAGAIN && errno != EINTR) {
            // EOF, or EIO once the child and its pty are gone.
            pauseOutput()
            onEnded?()
        }
    }

    private func flushInput() {
        guard !stopped else { return }
        while !inbox.isEmpty {
            let count = inbox.withUnsafeBytes { Darwin.write(pty.masterFD, $0.baseAddress, $0.count) }
            if count > 0 {
                inbox.removeFirst(count)
            } else {
                break // EAGAIN: the child is behind; the write source says when
            }
        }
        if inbox.isEmpty, writing {
            writing = false
            writeSource.suspend()
        } else if !inbox.isEmpty, !writing {
            writing = true
            writeSource.resume()
        }
    }
}

// MARK: - Socket helpers

private enum Socket {
    static func setNonBlocking(_ fd: Int32) -> Bool {
        let flags = fcntl(fd, F_GETFL)
        return flags >= 0 && fcntl(fd, F_SETFL, flags | O_NONBLOCK) == 0
    }

    /// The host part of "ip:port" ("[v6]:port" too).
    static func host(of remote: String) -> String {
        guard let colon = remote.lastIndex(of: ":") else { return remote }
        return String(remote[..<colon]).trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
    }
}
