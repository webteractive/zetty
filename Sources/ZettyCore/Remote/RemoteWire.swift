import Foundation

/// Constants both ends of a remote-machines connection agree on.
public enum RemoteProtocol {
    /// Bump when a message changes incompatibly. A peer on another version is
    /// shown as "needs update" rather than dropped.
    /// 3: the pairing-key challenge-response (`RemoteAuth`).
    /// 4: the repaint and size-moved terminal frames (`RemoteSizeHandoff`).
    /// 5: Zetty's own Tailscale node; trust by Tailscale identity, so the
    /// pairing-key challenge and proof are gone and the hello carries the
    /// machine ID.
    public static let version = 5
    public static let defaultPort: UInt16 = 47_391
    /// `ZETTY_REMOTE_PORT` names the environment variable that moves serving,
    /// dialling and relays to another port, read once at launch. It exists
    /// so a test pair (`scripts/remote-e2e.sh`) can run beside the real
    /// pair, which keeps the default port. Only the port moves: listening
    /// still happens only through Zetty's own Tailscale node.
    public static let portVariable = "ZETTY_REMOTE_PORT"
    public static let port: UInt16 = port(in: ProcessInfo.processInfo.environment)

    /// The port `environment` asks for. Anything but a whole number from
    /// 1024 to 65535 is ignored, so a typo falls back to the default
    /// instead of serving on a privileged or random port.
    public static func port(in environment: [String: String]) -> UInt16 {
        port(in: environment, variable: portVariable, default: defaultPort)
    }

    /// The server protocol's port on the same device (zettyd's, 47392):
    /// Other Macs keeps 47391, which zettyd hands to the app.
    public static let defaultServerPort: UInt16 = 47_392
    public static let serverPortVariable = "ZETTY_SERVER_PORT"

    /// The port `variable` in `environment` asks for, else `fallback`.
    public static func port(in environment: [String: String], variable: String,
                            default fallback: UInt16) -> UInt16 {
        guard let raw = environment[variable], let value = UInt16(raw), value >= 1_024 else {
            return fallback
        }
        return value
    }
    /// A frame larger than this ends the connection before its body is read,
    /// so a broken or hostile peer can't make Zetty buffer without bound.
    public static let maxFrameBytes = 8 * 1_048_576
    public static let helloTimeout: TimeInterval = 5
    /// The largest terminal frame payload either side accepts.
    public static let maxTerminalChunk = 1_048_576
    /// How long a relay waits for `attached` or `refused` after its hello.
    public static let attachTimeout: TimeInterval = 10

    /// Every remote-machines connection is one end of a socketpair that the
    /// Tailscale bridge splices to its tailnet connection, so the only option
    /// left is no SIGPIPE. Keepalive lives in the bridge (the serving side
    /// drops a vanished viewer in under a minute).
    public static func configureLink(_ fd: Int32) {
        var on: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
    }
}

/// What a relay asks for in its hello: one pane, at its own window size.
public struct RemoteAttachRequest: Codable, Equatable, Sendable {
    /// The pane's 8-hex short id (`SessionPersistence.shortID`).
    public let pane: String
    public let rows: UInt16
    public let cols: UInt16
    /// Replay full scrollback first. True only on a relay's first attach, so a
    /// reconnect doesn't print it twice.
    public let scrollback: Bool

    public init(pane: String, rows: UInt16, cols: UInt16, scrollback: Bool) {
        self.pane = pane
        self.rows = rows
        self.cols = cols
        self.scrollback = scrollback
    }

    /// 1 to 8 lowercase hex characters: the id ends up in a zmx session name,
    /// so nothing else gets that far.
    public var isValidPane: Bool {
        (1...8).contains(pane.count) && pane.allSatisfy { ("0"..."9").contains($0) || ("a"..."f").contains($0) }
    }
}

/// The first message each side sends.
public struct RemoteHello: Codable, Equatable, Sendable {
    public let machine: String
    public let zettyVersion: String
    public let protocolVersion: Int
    /// Set by a relay: this connection carries one pane's terminal, not the
    /// workspace feed.
    public let attach: RemoteAttachRequest?
    /// The sender's machine ID (`RemoteMachineID`): what the sidebar keys a
    /// Mac by, since its Tailscale node changes when it signs in again.
    public let machineID: String?
    /// What the sender does beyond `protocolVersion` (`RemoteFeature`).
    /// Optional and additive, so it needs no protocol bump: an older peer
    /// ignores the key, and one that sends none offers nothing.
    public let features: [String]?
    /// Set by `remote run`: this connection carries one command (the next
    /// frame, `RemoteMessage.command`) and its answer, then closes. Not in
    /// the hello itself, so a verb the server doesn't know still gets an
    /// answer instead of an undecodable hello.
    public let command: Bool?

    public init(machine: String, zettyVersion: String, protocolVersion: Int, attach: RemoteAttachRequest? = nil,
                machineID: String? = nil, features: [String]? = nil, command: Bool? = nil) {
        self.machine = machine
        self.zettyVersion = zettyVersion
        self.protocolVersion = protocolVersion
        self.attach = attach
        self.machineID = machineID
        self.features = features
        self.command = command
    }

    public func offers(_ feature: String) -> Bool {
        features?.contains(feature) ?? false
    }

    private enum CodingKeys: String, CodingKey {
        case machine, zettyVersion, protocolVersion, attach, machineID, features, command
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        machine = try c.decode(String.self, forKey: .machine)
        zettyVersion = try c.decode(String.self, forKey: .zettyVersion)
        protocolVersion = try c.decode(Int.self, forKey: .protocolVersion)
        attach = try c.decodeIfPresent(RemoteAttachRequest.self, forKey: .attach)
        machineID = try c.decodeIfPresent(String.self, forKey: .machineID)
        features = try c.decodeIfPresent([String].self, forKey: .features)
        command = try c.decodeIfPresent(Bool.self, forKey: .command)
    }
}

/// Names a serving Mac lists in its hello's `features`.
public enum RemoteFeature {
    /// Its served attach prints `RemoteSizeHandoff.attachMarker` as `zmx
    /// attach` starts, so the viewer's repaint timing counts from there.
    public static let attachMarker = "attach-marker"
    /// Its feed re-sends the latest snapshot after `FeedLiveness.resendInterval`
    /// of quiet, so a viewer can take a silent feed for a dead one.
    public static let feedHeartbeat = "feed-heartbeat"
    /// It takes `zetty remote run` commands: a hello with `command`, then
    /// one `RemoteMessage.command`, answered with `controlResult`.
    public static let remoteControl = "remote-control"
    /// It takes `TerminalFrame.visibility` from a relay (kind 5, which an
    /// older build drops the connection on): a server pane's session takes
    /// the smallest size among the views shown.
    public static let viewVisibility = "view-visibility"
    /// Its served panes write an empty data frame (`TerminalFrame.heartbeat`)
    /// after `FeedLiveness.resendInterval` of quiet, so a relay can take a
    /// silent pane for a dead link (the other Mac's zettyd restarted).
    public static let paneHeartbeat = "pane-heartbeat"
    /// It opens a project moved to it (`zetty move`'s `move-in`).
    public static let projectMove = "project-move"
    /// Everything this build offers.
    public static let all = [attachMarker, feedHeartbeat, remoteControl, viewVisibility, paneHeartbeat, projectMove]
}

/// Everything that crosses a remote-machines connection.
public enum RemoteMessage: Codable, Equatable, Sendable {
    case hello(RemoteHello)
    case snapshot(StatusSnapshot)
    /// A plain-words reason, sent just before the server closes.
    case refused(String)
    /// The server accepted an attach. Binary `TerminalFrame`s follow.
    case attached
    /// `remote run`: one `ControlRequest`'s JSON, sent after a command hello.
    /// Text, so the serving Mac decodes it itself and can say what it
    /// doesn't understand (`RemoteCommandDecoding`).
    case command(String)
    /// The serving Mac's answer to `command`. The server closes after it.
    case controlResult(ControlResponse)

    private enum CodingKeys: String, CodingKey { case type, hello, snapshot, reason, json, result }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .type) {
        case "hello": self = .hello(try c.decode(RemoteHello.self, forKey: .hello))
        case "snapshot": self = .snapshot(try c.decode(StatusSnapshot.self, forKey: .snapshot))
        case "refused": self = .refused(try c.decode(String.self, forKey: .reason))
        case "attached": self = .attached
        case "command": self = .command(try c.decode(String.self, forKey: .json))
        case "control-result": self = .controlResult(try c.decode(ControlResponse.self, forKey: .result))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c,
                                                   debugDescription: "unknown message type \(other)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .hello(let hello):
            try c.encode("hello", forKey: .type)
            try c.encode(hello, forKey: .hello)
        case .snapshot(let snapshot):
            try c.encode("snapshot", forKey: .type)
            try c.encode(snapshot, forKey: .snapshot)
        case .refused(let reason):
            try c.encode("refused", forKey: .type)
            try c.encode(reason, forKey: .reason)
        case .attached:
            try c.encode("attached", forKey: .type)
        case .command(let json):
            try c.encode("command", forKey: .type)
            try c.encode(json, forKey: .json)
        case .controlResult(let response):
            try c.encode("control-result", forKey: .type)
            try c.encode(response, forKey: .result)
        }
    }
}

/// A frame is a 4-byte big-endian length, then that many bytes of JSON.
public enum RemoteFrame {
    public static func encode(_ message: RemoteMessage) throws -> Data {
        let body = try JSONEncoder().encode(message)
        var length = UInt32(body.count).bigEndian
        return Data(bytes: &length, count: 4) + body
    }
}

/// Reassembles frames from bytes as they arrive, in any chunking.
public struct RemoteFrameDecoder {
    public enum Failure: Error, Equatable { case tooLarge(Int), malformed }

    private var buffer = Data()

    public init() {}

    /// Appends `bytes` and returns every message now complete, up to
    /// `stopAfter` of them; the rest stays buffered. Throws on the first bad
    /// frame; the connection should then be closed.
    ///
    /// A terminal connection switches to binary frames after its handshake, so
    /// its reader decodes one message at a time and hands what follows to a
    /// `TerminalFrameDecoder` with `takeRemainder()`.
    public mutating func push(_ bytes: Data, stopAfter: Int = .max) throws -> [RemoteMessage] {
        buffer.append(bytes)
        var messages: [RemoteMessage] = []
        while messages.count < stopAfter, buffer.count >= 4 {
            let length = buffer.prefix(4).reduce(0) { $0 << 8 | Int($1) }
            guard length <= RemoteProtocol.maxFrameBytes else { throw Failure.tooLarge(length) }
            guard buffer.count >= 4 + length else { break }
            let body = buffer.subdata(in: buffer.startIndex + 4 ..< buffer.startIndex + 4 + length)
            buffer = Data(buffer.dropFirst(4 + length))
            do {
                messages.append(try JSONDecoder().decode(RemoteMessage.self, from: body))
            } catch {
                throw Failure.malformed
            }
        }
        return messages
    }

    /// The bytes buffered past the last decoded frame. Empties the buffer.
    public mutating func takeRemainder() -> Data {
        defer { buffer = Data() }
        return buffer
    }
}
