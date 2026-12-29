import Foundation
import os
import ZettyCore
import ZettyGhostty

/// The app end of the `Zetty` CLI: a Unix-domain socket at
/// `~/.zetty/zetty.sock` speaking one JSON object per line
/// (`ControlWire`), one request → one response per connection.
///
/// Socket IO runs on a private queue and the request handler is invoked on
/// that queue — NOT the main thread — so slow work (zmx subprocesses for
/// `capture`) can't freeze the UI. Handlers hop to main themselves for
/// anything that reads UI/workspace state. Same-user only (0600 socket).
final class ControlSocketServer {

    static var defaultSocketURL: URL {
        URL(fileURLWithPath: NSHomeDirectory())
            .appendingPathComponent(".zetty", isDirectory: true)
            .appendingPathComponent("zetty.sock")
    }

    private let socketURL: URL
    private let handler: (ControlRequest) -> ControlResponse
    /// Dials another Mac for a `zetty attach` relay (`remote-connect`): the
    /// connected descriptor, or the words to send back instead. Runs on
    /// `remoteQueue`, since a dial can take seconds and the accept queue is
    /// serial.
    var remoteConnector: ((String) -> Result<Int32, RemoteConnectFailure>)?
    /// Answers `remote-sign-in` on `remoteQueue`: it waits seconds for
    /// Tailscale's page, which must not hold the serial accept queue.
    var signInResponder: (() -> ControlResponse)?
    /// Answers `remote-run` (machine, request) on `remoteQueue`: it dials
    /// another Mac and waits up to two minutes for its answer, which must
    /// not hold the serial accept queue.
    var remoteRunner: ((String, ControlRequest) -> ControlResponse)?
    /// Answers `move`, `move --resume` and `move-in` on `remoteQueue`: a
    /// move may take an hour, which must not hold the serial accept queue.
    /// It calls `reply` once, and may go on after (a move parks the project
    /// only once the asking CLI has its answer).
    var moveRunner: ((ControlRequest, _ reply: @escaping (ControlResponse) -> Void) -> Void)?
    private let queue = DispatchQueue(label: "co.webteractive.zetty.control-socket")
    private let remoteQueue = DispatchQueue(label: "co.webteractive.zetty.control-socket.remote",
                                            qos: .userInitiated, attributes: .concurrent)
    private var listenerFD: Int32 = -1
    private var acceptSource: DispatchSourceRead?
    /// True once this instance bound the socket file, so `stop()` (on main)
    /// never unlinks a socket another running Zetty is listening on.
    private let ownsSocket = OSAllocatedUnfairLock(initialState: false)
    /// Seconds a client gets to send its request line, and to take the reply.
    private static let exchangeTimeout: TimeInterval = 10

    init(
        socketURL: URL = ControlSocketServer.defaultSocketURL,
        handler: @escaping (ControlRequest) -> ControlResponse
    ) {
        self.socketURL = socketURL
        self.handler = handler
    }

    func start() {
        queue.async { [self] in listen() }
    }

    /// Runs `request` through the same handler as a request from this Mac's
    /// own socket, on the same serial queue, so remote and local commands
    /// take turns and each gated one gets its own fresh foreground reading.
    /// Never waits: `completion` is called on that queue.
    func perform(_ request: ControlRequest, completion: @escaping (ControlResponse) -> Void) {
        if Self.isMove(request), let runner = moveRunner {
            remoteQueue.async { runner(request, completion) }
            return
        }
        let handler = handler
        queue.async { completion(handler(request)) }
    }

    /// Called from applicationWillTerminate on main, so it must not wait for
    /// `queue`: a handler there may be inside `DispatchQueue.main.sync`, and
    /// waiting for it deadlocked `zetty quit` (ReleaseGuardTests). The socket
    /// file goes at once, so no new client reaches a quitting app; the
    /// listener closes on the queue, or with the process.
    func stop() {
        if ownsSocket.withLock({ $0 }) { unlink(socketURL.path) }
        queue.async { [self] in
            acceptSource?.cancel()
            acceptSource = nil
            if listenerFD >= 0 { close(listenerFD) }
            listenerFD = -1
        }
    }

    // MARK: - Listener

    /// True if a server is currently accepting connections at `path` — used to
    /// avoid unlinking a live instance's socket.
    private static func socketIsLive(at path: String) -> Bool {
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return false }
        defer { close(fd) }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = path.utf8CString
        guard pathBytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { return false }
        withUnsafeMutableBytes(of: &address.sun_path) { destination in
            pathBytes.withUnsafeBytes { source in
                destination.copyMemory(from: UnsafeRawBufferPointer(start: source.baseAddress, count: source.count))
            }
        }
        let connected = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        return connected == 0
    }

    private func listen() {
        let path = socketURL.path
        try? FileManager.default.createDirectory(
            at: socketURL.deletingLastPathComponent(), withIntermediateDirectories: true
        )
        // Don't steal a LIVE socket: if another instance is already listening,
        // leave its socket alone (unlinking it would break the running app's
        // CLI). Only remove a stale/dead socket before binding our own.
        if Self.socketIsLive(at: path) { return }
        unlink(path)   // stale socket from a previous run

        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return }

        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = path.utf8CString   // NUL-terminated
        guard pathBytes.count <= MemoryLayout.size(ofValue: address.sun_path) else {
            close(fd)
            return
        }
        withUnsafeMutableBytes(of: &address.sun_path) { destination in
            pathBytes.withUnsafeBytes { source in
                destination.copyMemory(from: UnsafeRawBufferPointer(start: source.baseAddress, count: source.count))
            }
        }

        let bound = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bound == 0, Darwin.listen(fd, 8) == 0 else {
            close(fd)
            return
        }
        chmod(path, 0o600)
        ownsSocket.withLock { $0 = true }

        listenerFD = fd
        let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
        source.setEventHandler { [weak self] in self?.acceptOne() }
        source.resume()
        acceptSource = source
    }

    // MARK: - Connections

    private func acceptOne() {
        let clientFD = accept(listenerFD, nil, nil)
        guard clientFD >= 0 else { return }
        defer { close(clientFD) }

        // A client that vanished mid-exchange must not take the app with it:
        // without SO_NOSIGPIPE, writing to its closed socket raises SIGPIPE,
        // whose default disposition terminates the process.
        var on: Int32 = 1
        setsockopt(clientFD, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
        // And a client that connects but never completes a line must not wedge
        // the (serial) accept queue forever — bound both directions. The socket
        // timeouts bound one blocking call; `ControlSocketIO` bounds the whole
        // exchange, including retries after EINTR/EAGAIN.
        var timeout = timeval(tv_sec: __darwin_time_t(Self.exchangeTimeout), tv_usec: 0)
        setsockopt(clientFD, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(clientFD, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))

        let response: ControlResponse
        if let line = ControlSocketIO.readLine(from: clientFD, timeout: Self.exchangeTimeout),
           let request = try? ControlWire.decodeRequest(line) {
            if case .remoteConnect(let address) = request {
                handOverConnection(to: address, client: clientFD)
                return
            }
            if case .remoteSignIn = request {
                answerSignIn(client: clientFD)
                return
            }
            if case .remoteRun(let machine, let inner) = request {
                answerRemoteRun(machine: machine, request: inner, client: clientFD)
                return
            }
            if Self.isMove(request), let runner = moveRunner {
                answerMove(request, runner: runner, client: clientFD)
                return
            }
            response = handler(request)
        } else {
            response = .error("malformed request")
        }

        guard let out = try? ControlWire.encodeLine(response) else { return }
        ControlSocketIO.writeAll(Array(out.utf8), to: clientFD, timeout: Self.exchangeTimeout)
    }

    /// Answers a relay's `remote-connect` off the accept queue: `.ok` with
    /// the connected descriptor riding on it, or `.error`. Our copy of the
    /// connection stays open until the relay has taken it (`handOver`).
    private func handOverConnection(to address: String, client clientFD: Int32) {
        let client = dup(clientFD)
        guard client >= 0 else { return }
        let connector = remoteConnector
        remoteQueue.async {
            defer { close(client) }
            let result = connector?(address) ?? .failure(.refused("This Zetty doesn't show other Macs"))
            switch result {
            case .success(let connection):
                guard let line = try? ControlWire.encodeLine(ControlResponse.ok) else { close(connection); return }
                FDPassing.handOver(fd: connection, over: client, line: Data(line.utf8), waitUpTo: Self.exchangeTimeout)
            case .failure(let failure):
                guard let line = try? ControlWire.encodeLine(ControlResponse.error(failure.message)) else { return }
                ControlSocketIO.writeAll(Array(line.utf8), to: client, timeout: Self.exchangeTimeout)
            }
        }
    }
}

extension ControlSocketServer {
    /// `remote-sign-in`, answered off the accept queue.
    private func answerSignIn(client clientFD: Int32) {
        let client = dup(clientFD)
        guard client >= 0 else { return }
        let responder = signInResponder
        remoteQueue.async {
            defer { close(client) }
            let response = responder?() ?? .error("This Zetty can't sign in to Tailscale")
            guard let line = try? ControlWire.encodeLine(response) else { return }
            ControlSocketIO.writeAll(Array(line.utf8), to: client, timeout: Self.exchangeTimeout)
        }
    }
}

extension ControlSocketServer {
    private static func isMove(_ request: ControlRequest) -> Bool {
        switch request {
        case .moveProject, .moveResume, .moveIn: return true
        default: return false
        }
    }

    /// A move, answered on `remoteQueue`, off the accept queue. The client
    /// is closed once answered, while the move may go on.
    private func answerMove(_ request: ControlRequest,
                            runner: @escaping (ControlRequest, @escaping (ControlResponse) -> Void) -> Void,
                            client clientFD: Int32) {
        let client = dup(clientFD)
        guard client >= 0 else { return }
        remoteQueue.async {
            let answered = OSAllocatedUnfairLock(initialState: false)
            runner(request) { response in
                guard !answered.withLock({ was in defer { was = true }; return was }) else { return }
                defer { close(client) }
                guard let line = try? ControlWire.encodeLine(response) else { return }
                ControlSocketIO.writeAll(Array(line.utf8), to: client, timeout: Self.exchangeTimeout)
            }
        }
    }

    /// `remote-run`, answered off the accept queue. The CLI waits longer
    /// (`ControlCLI.remoteRunTimeout`) than the runner can take
    /// (`RemoteCommandExchange.worstCase`), so its answer always arrives.
    private func answerRemoteRun(machine: String, request: ControlRequest, client clientFD: Int32) {
        let client = dup(clientFD)
        guard client >= 0 else { return }
        let runner = remoteRunner
        remoteQueue.async {
            defer { close(client) }
            let response = runner?(machine, request) ?? .error("This Zetty can't reach other Macs")
            guard let line = try? ControlWire.encodeLine(response) else { return }
            ControlSocketIO.writeAll(Array(line.utf8), to: client, timeout: Self.exchangeTimeout)
        }
    }
}

/// Why the app won't hand a relay a connection.
enum RemoteConnectFailure: Error {
    /// Tried and failed: the relay retries.
    case unreachable(String)
    /// Won't try: the relay shows it and stops.
    case refused(String)

    var message: String {
        switch self {
        case .unreachable(let address): RemoteConnectReply.unreachablePrefix + address
        case .refused(let reason): reason
        }
    }
}
