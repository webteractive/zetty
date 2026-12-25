import Foundation
internal import ZettyClientC

/// One event of a stream, delivered on the library's reader thread.
public enum ServerEvent: Sendable {
    /// A control message as JSON (`workspace_changed`, `attached`, …).
    case control(String)
    /// Bytes the session wrote.
    case output(Data)
    /// The stream ended, and why (possibly empty). Always the last event.
    case end(String)
}

/// The Swift side of a stream's callback, kept alive until the library has
/// promised never to call it again (`zc_stream_close` returned).
private final class EventSink {
    let onEvent: @Sendable (ServerEvent) -> Void
    init(_ onEvent: @escaping @Sendable (ServerEvent) -> Void) { self.onEvent = onEvent }
}

private let deliver: zc_on_event = { ctx, kind, bytes, len in
    guard let ctx else { return }
    let sink = Unmanaged<EventSink>.fromOpaque(ctx).takeUnretainedValue()
    // The bytes are valid only during this call: copy them.
    let data = bytes.map { Data(bytes: $0, count: len) } ?? Data()
    switch kind {
    case 0: sink.onEvent(.control(String(decoding: data, as: UTF8.self)))
    case 1: sink.onEvent(.output(data))
    default: sink.onEvent(.end(String(decoding: data, as: UTF8.self)))
    }
}

/// A live stream from a server: its workspace (`subscribe`) or one pane
/// session (`attach`). Events arrive on the library's reader thread, and the
/// first may arrive before the factory returns. `input` can block while the
/// session is not reading: keep it off the main thread. `close()` waits for
/// a running callback, so a callback must never wait on a thread that
/// closes its stream. The callback retains what it captures until `close()`:
/// capturing the stream itself strongly keeps it alive for good.
public final class ServerStream: @unchecked Sendable {
    /// Guards `stream`, `closing` and `inFlight`, and signals when the last
    /// call in flight returns.
    private let state = NSCondition()
    private var stream: OpaquePointer?
    private var closing = false
    /// Calls inside the library now; `close()` frees the handle only at 0.
    private var inFlight = 0
    private let sink: Unmanaged<EventSink>
    #if DEBUG
    /// Test seam: runs inside `input` after it has taken the handle and
    /// before it calls into the library. Debug builds only (the tests).
    var beforeCall: (@Sendable () -> Void)?
    #endif

    private init(
        _ open: (zc_on_event, UnsafeMutableRawPointer, UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>) -> OpaquePointer?,
        what: String,
        onEvent: @escaping @Sendable (ServerEvent) -> Void
    ) throws {
        let sink = Unmanaged.passRetained(EventSink(onEvent))
        var error: UnsafeMutablePointer<CChar>?
        guard let stream = open(deliver, sink.toOpaque(), &error) else {
            // No stream was made, so the callback never runs.
            sink.release()
            throw failure(error, "cannot open \(what)")
        }
        self.stream = stream
        self.sink = sink
    }

    deinit { close() }

    /// The server's workspace: the current `workspace_changed`, then every
    /// change.
    public static func subscribe(
        socket: String, client: String,
        onEvent: @escaping @Sendable (ServerEvent) -> Void
    ) throws -> ServerStream {
        try ServerStream({ zc_subscribe(socket, client, $0, $1, $2) }, what: "the workspace", onEvent: onEvent)
    }

    /// Pane session `session` at `cols` x `rows`, through its holder: an
    /// `attached` message, the screen so far and then its output, and an
    /// `exited` message before the end. `shown`: the view is on screen
    /// (`visibility`).
    public static func attach(
        socket: String, client: String, session: String, cols: UInt16, rows: UInt16,
        shown: Bool = true, onEvent: @escaping @Sendable (ServerEvent) -> Void
    ) throws -> ServerStream {
        try ServerStream(
            { zc_attach(socket, client, session, cols, rows, shown, $0, $1, $2) },
            what: "session \(session)", onEvent: onEvent)
    }

    /// Types `data` into the session. False on a subscription, and once the
    /// stream has ended or been closed; a write that fails ends the stream.
    @discardableResult
    public func input(_ data: Data) -> Bool {
        guard let stream = enter() else { return false }
        defer { leave() }
        #if DEBUG
        beforeCall?()
        #endif
        return data.withUnsafeBytes { raw in
            zc_stream_input(stream, raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
        }
    }

    /// Tells the session its new size. False as `input`.
    @discardableResult
    public func resize(cols: UInt16, rows: UInt16) -> Bool {
        guard let stream = enter() else { return false }
        defer { leave() }
        return zc_stream_resize(stream, cols, rows)
    }

    /// Tells the session's holder whether the view is on screen: the session
    /// takes the smallest size among the views shown. Only for a holder
    /// whose `attached` said `shared`; an older one answers with an error
    /// event. False as `input`.
    @discardableResult
    public func visibility(shown: Bool) -> Bool {
        guard let stream = enter() else { return false }
        defer { leave() }
        return zc_stream_visibility(stream, shown)
    }

    /// Stops the stream from any thread without freeing it: a blocked
    /// `input` returns false at once, and no end event follows.
    public func interrupt() {
        guard let stream = enter() else { return }
        defer { leave() }
        _ = zc_stream_interrupt(stream)
    }

    /// Ends the stream; once it returns, no event is delivered and no call is
    /// inside the library. Safe from any thread, more than once, and while
    /// other threads are in `input` or `resize`: it stops them (they return
    /// false), waits for them, then frees the handle. Not from inside this
    /// stream's own callback while another thread is in `input` on a stalled
    /// session, which it would wait for.
    public func close() {
        state.lock()
        guard !closing, let stream else {
            state.unlock()
            return
        }
        closing = true
        // Safe beside calls in flight (the header's interrupt contract):
        // unblocks a stalled input so the wait below ends.
        _ = zc_stream_interrupt(stream)
        while inFlight > 0 { state.wait() }
        self.stream = nil
        state.unlock()
        zc_stream_close(stream)
        sink.release()
    }

    /// The handle for one call, counted, or nil once closing.
    private func enter() -> OpaquePointer? {
        state.lock(); defer { state.unlock() }
        guard !closing, let stream else { return nil }
        inFlight += 1
        return stream
    }

    private func leave() {
        state.lock(); defer { state.unlock() }
        inFlight -= 1
        if inFlight == 0 { state.broadcast() }
    }
}
