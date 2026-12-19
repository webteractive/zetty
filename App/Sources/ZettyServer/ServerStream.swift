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
/// closes its stream.
public final class ServerStream: @unchecked Sendable {
    private let lock = NSLock()
    private var stream: OpaquePointer?
    private let sink: Unmanaged<EventSink>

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
    /// `exited` message before the end.
    public static func attach(
        socket: String, client: String, session: String, cols: UInt16, rows: UInt16,
        onEvent: @escaping @Sendable (ServerEvent) -> Void
    ) throws -> ServerStream {
        try ServerStream(
            { zc_attach(socket, client, session, cols, rows, $0, $1, $2) },
            what: "session \(session)", onEvent: onEvent)
    }

    /// Types `data` into the session. False once the stream has ended or
    /// been closed.
    @discardableResult
    public func input(_ data: Data) -> Bool {
        guard let stream = current else { return false }
        return data.withUnsafeBytes { raw in
            zc_stream_input(stream, raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
        }
    }

    /// Tells the session its new size.
    @discardableResult
    public func resize(cols: UInt16, rows: UInt16) -> Bool {
        guard let stream = current else { return false }
        return zc_stream_resize(stream, cols, rows)
    }

    /// Stops the stream from any thread without freeing it: a blocked
    /// `input` returns false at once, and no end event follows.
    public func interrupt() {
        guard let stream = current else { return }
        _ = zc_stream_interrupt(stream)
    }

    /// Ends the stream; once it returns, no event is delivered. Safe to call
    /// more than once. Call it after every other call on this stream has
    /// returned (`interrupt()` first to unblock one).
    public func close() {
        lock.lock()
        let stream = self.stream
        self.stream = nil
        lock.unlock()
        guard let stream else { return }
        zc_stream_close(stream)
        sink.release()
    }

    private var current: OpaquePointer? {
        lock.lock(); defer { lock.unlock() }
        return stream
    }
}
