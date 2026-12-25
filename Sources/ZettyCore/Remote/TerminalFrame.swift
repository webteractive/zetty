import Foundation

/// What crosses a terminal connection once the server has sent `attached`.
///
/// One kind byte (0 data, 1 resize, 2 ended, 3 repaint, 4 size moved, 5
/// visibility), a 4-byte big-endian length, then the payload. Resize is rows
/// then cols, each a big-endian `UInt16`; ended is a plain-words UTF-8
/// reason; repaint and size moved carry nothing; visibility is one byte, 1
/// shown. A build before visibility drops the connection on kind 5, so it
/// goes only to a server that offers `RemoteFeature.viewVisibility`.
public enum TerminalFrame: Equatable, Sendable {
    /// A served pane's keepalive (`RemoteFeature.paneHeartbeat`): no bytes.
    public static let heartbeat = TerminalFrame.data(Data())

    /// Bytes for the pty: keystrokes one way, output the other.
    case data(Data)
    /// The relay's window size changed.
    case resize(rows: UInt16, cols: UInt16)
    /// The pane went away on the serving Mac; the connection closes after.
    case ended(String)
    /// From the relay: it has just taken the session's size, so restart its
    /// attach from a clean screen (`RemoteSizeHandoff`).
    case repaint
    /// From the server: another screen drives the session's size now, so the
    /// relay must take it back before its view is right again.
    case sizeMoved
    /// From the relay: its view went on or off screen. A server pane's
    /// session takes the smallest size among the views shown.
    case visibility(shown: Bool)

    public func encode() -> Data {
        let kind: UInt8
        let payload: Data
        switch self {
        case .data(let bytes):
            kind = 0
            payload = bytes
        case .resize(let rows, let cols):
            kind = 1
            payload = Data([UInt8(rows >> 8), UInt8(rows & 0xFF), UInt8(cols >> 8), UInt8(cols & 0xFF)])
        case .ended(let reason):
            kind = 2
            payload = Data(reason.utf8)
        case .repaint:
            kind = 3
            payload = Data()
        case .sizeMoved:
            kind = 4
            payload = Data()
        case .visibility(let shown):
            kind = 5
            payload = Data([shown ? 1 : 0])
        }
        var length = UInt32(payload.count).bigEndian
        return Data([kind]) + Data(bytes: &length, count: 4) + payload
    }
}

/// Reassembles terminal frames from bytes as they arrive, in any chunking.
public struct TerminalFrameDecoder {
    public enum Failure: Error, Equatable { case tooLarge(Int), malformed }

    private static let headerSize = 5
    private var buffer = Data()

    /// `seed` is what the JSON decoder buffered past the handshake.
    public init(seed: Data = Data()) {
        buffer = seed
    }

    /// Appends `bytes` and returns every frame now complete. Throws on the
    /// first bad frame; the connection should then be closed.
    public mutating func push(_ bytes: Data) throws -> [TerminalFrame] {
        buffer.append(bytes)
        var frames: [TerminalFrame] = []
        while buffer.count >= Self.headerSize {
            let start = buffer.startIndex
            let kind = buffer[start]
            let length = buffer[start + 1 ..< start + 5].reduce(0) { $0 << 8 | Int($1) }
            guard kind <= 5 else { throw Failure.malformed }
            guard length <= RemoteProtocol.maxTerminalChunk else { throw Failure.tooLarge(length) }
            guard buffer.count >= Self.headerSize + length else { break }
            let payload = buffer.subdata(in: start + 5 ..< start + 5 + length)
            buffer = Data(buffer.dropFirst(Self.headerSize + length))
            switch kind {
            case 0:
                frames.append(.data(payload))
            case 1:
                guard payload.count == 4 else { throw Failure.malformed }
                let p = [UInt8](payload)
                frames.append(.resize(rows: UInt16(p[0]) << 8 | UInt16(p[1]),
                                      cols: UInt16(p[2]) << 8 | UInt16(p[3])))
            case 3:
                guard payload.isEmpty else { throw Failure.malformed }
                frames.append(.repaint)
            case 4:
                guard payload.isEmpty else { throw Failure.malformed }
                frames.append(.sizeMoved)
            case 5:
                guard payload.count == 1 else { throw Failure.malformed }
                frames.append(.visibility(shown: payload[payload.startIndex] != 0))
            default:
                guard let reason = String(data: payload, encoding: .utf8) else { throw Failure.malformed }
                frames.append(.ended(reason))
            }
        }
        return frames
    }
}
