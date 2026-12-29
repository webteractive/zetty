import Foundation
import Testing
@testable import ZettyServer

/// A server that welcomes one client, records its request, answers with
/// `replies` and then stays silent until `stop` (or hangs up at once when
/// `hangUp`). It speaks the frames zettyd does: a 4-byte big-endian length,
/// a kind byte (0, control) and the message as JSON.
private final class ScriptedServer: @unchecked Sendable {
    let dir: String
    var socket: String { dir + "/s.sock" }
    private let listener: Int32
    private let lock = NSLock()
    private var asked: [String: Any]?
    private let done = DispatchSemaphore(value: 0)

    init(replies: [[String: Any]], hangUp: Bool = false) throws {
        var template = Array("/tmp/zmv-XXXXXX".utf8CString)
        guard mkdtemp(&template) != nil else { throw ServerError(message: "mkdtemp failed") }
        dir = String(cString: template)
        listener = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let path = Array((dir + "/s.sock").utf8CString)
        withUnsafeMutableBytes(of: &addr.sun_path) { raw in
            for (i, byte) in path.enumerated() where i < raw.count { raw[i] = UInt8(bitPattern: byte) }
        }
        let bound = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(listener, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bound == 0, listen(listener, 1) == 0 else { throw ServerError(message: "bind failed") }
        let fd = listener
        Thread.detachNewThread { [self] in
            let client = accept(fd, nil, nil)
            guard client >= 0 else { return }
            defer { close(client) }
            _ = Self.read(client) // hello
            Self.write(client, ["type": "welcome", "version": 1, "server": "fake"])
            let request = Self.read(client)
            lock.lock(); asked = request; lock.unlock()
            for reply in replies { Self.write(client, reply) }
            if !hangUp { done.wait() }
        }
    }

    var request: [String: Any]? { lock.lock(); defer { lock.unlock() }; return asked }

    func stop() {
        done.signal()
        close(listener)
        try? FileManager.default.removeItem(atPath: dir)
    }

    private static func write(_ fd: Int32, _ msg: [String: Any]) {
        let json = try! JSONSerialization.data(withJSONObject: msg)
        var frame = Data()
        var length = UInt32(json.count + 1).bigEndian
        frame.append(Data(bytes: &length, count: 4))
        frame.append(0)
        frame.append(json)
        frame.withUnsafeBytes { _ = Darwin.write(fd, $0.baseAddress, frame.count) }
    }

    private static func read(_ fd: Int32) -> [String: Any]? {
        func exactly(_ n: Int) -> Data? {
            var data = Data(count: n)
            var got = 0
            while got < n {
                let r = data.withUnsafeMutableBytes { Darwin.read(fd, $0.baseAddress! + got, n - got) }
                guard r > 0 else { return nil }
                got += r
            }
            return data
        }
        guard let head = exactly(4) else { return nil }
        let length = Int(head.withUnsafeBytes { $0.load(as: UInt32.self).bigEndian })
        guard let body = exactly(length), body.first == 0 else { return nil }
        return try? JSONSerialization.jsonObject(with: body.dropFirst()) as? [String: Any]
    }
}

@Suite(.serialized) struct ServerMovesTests {
    @Test func sendReportsProgressThenPath() throws {
        let s = try ScriptedServer(replies: [
            ["type": "move_progress", "sent": 10, "total": 20, "files": 1],
            ["type": "move_progress", "sent": 20, "total": 20, "files": 2],
            ["type": "move_sent", "path": "/Users/me/api", "summary": ["mode": "full", "files": 2]],
        ])
        defer { s.stop() }
        var seen: [[UInt64]] = []
        let sent = try ServerMoves.send(socket: s.socket, id: "m1", root: "/Users/me/api", peer: "mini",
                                        manifest: ["version": 1]) { sent, total, files in
            seen.append([sent, total, files])
        }
        #expect(seen == [[10, 20, 1], [20, 20, 2]])
        #expect(sent.path == "/Users/me/api")
        #expect(sent.summary["mode"] as? String == "full")
        let asked = try #require(s.request)
        #expect(asked["type"] as? String == "move_send")
        #expect(asked["id"] as? String == "m1")
        #expect(asked["root"] as? String == "/Users/me/api")
        #expect(asked["peer"] as? String == "mini")
        #expect((asked["manifest"] as? [String: Any])?["version"] as? Int == 1)
    }

    /// Sixty seconds of silence (here a fraction of one) is a drop: the move
    /// may have landed, and the caller is told so, never left waiting.
    @Test func sendSilenceIsADrop() throws {
        let s = try ScriptedServer(replies: [["type": "move_progress", "sent": 1, "total": 2, "files": 1]])
        defer { s.stop() }
        let started = Date()
        #expect(throws: MoveDropped.self) {
            _ = try ServerMoves.send(socket: s.socket, id: "m1", root: "/r", peer: "mini", manifest: [:],
                                     silence: 0.5) { _, _, _ in }
        }
        #expect(Date().timeIntervalSince(started) < 5)
    }

    /// A connection that ends before the move's answer is a drop too.
    @Test func aConnectionLostMidMoveIsADrop() throws {
        let s = try ScriptedServer(replies: [["type": "move_progress", "sent": 1, "total": 2, "files": 1]],
                                   hangUp: true)
        defer { s.stop() }
        #expect(throws: MoveDropped.self) {
            _ = try ServerMoves.send(socket: s.socket, id: "m1", root: "/r", peer: "mini", manifest: [:]) { _, _, _ in }
        }
    }

    /// A refusal is the server's own words, not a drop: nothing moved.
    @Test func aRefusalIsTheServersWords() throws {
        let s = try ScriptedServer(replies: [
            ["type": "error", "code": "refused", "message": "a folder already at /x was not put there by a move"],
        ])
        defer { s.stop() }
        let error = #expect(throws: ServerError.self) {
            _ = try ServerMoves.send(socket: s.socket, id: "m1", root: "/r", peer: "mini", manifest: [:]) { _, _, _ in }
        }
        #expect(error?.message.contains("not put there by a move") == true)
    }

    @Test func planReturnsThePlan() throws {
        let s = try ScriptedServer(replies: [["type": "move_planned", "plan": ["mode": "git", "bytes": 5]]])
        defer { s.stop() }
        let plan = try ServerMoves.plan(socket: s.socket, root: "/r", peer: "mini", timeout: 5)
        #expect(plan["mode"] as? String == "git")
        #expect(s.request?["type"] as? String == "move_plan")
    }

    @Test func landedReadsPathAndManifest() throws {
        let s = try ScriptedServer(replies: [
            ["type": "move_info", "path": "/Users/me/api", "manifest": ["version": 1, "name": "api"]],
        ])
        defer { s.stop() }
        let landed = try ServerMoves.landed(socket: s.socket, id: "m1", timeout: 5)
        #expect(landed.path == "/Users/me/api")
        let manifest = try JSONSerialization.jsonObject(with: landed.manifest) as? [String: Any]
        #expect(manifest?["name"] as? String == "api")
        #expect(s.request?["type"] as? String == "get_move")
        #expect(s.request?["id"] as? String == "m1")
    }

    /// Brief-only is the server's handoff with `brief_only`: the agent
    /// writes its brief and quits, and nothing starts on it.
    @Test func briefOnlyAsksTheServerForABriefAndNothingElse() {
        let msg = ServerMoves.briefOnlyRequest(pane: "abc", force: true)
        #expect(msg["type"] as? String == "handoff")
        #expect(msg["pane"] as? String == "abc")
        #expect(msg["brief_only"] as? Bool == true)
        #expect(msg["asking"] as? Bool == false)
        #expect(msg["force"] as? Bool == true)
        #expect(msg["to"] == nil)
    }

    /// Where the agent core and zettyd write a pane's brief
    /// (`zetty_agent_core::lines::brief_path`).
    @Test func theBriefLandsWhereTheCoreWritesIt() {
        #expect(ServerMoves.briefPath(pane: "abc", home: "/Users/me") == "/Users/me/.zetty/transfers/abc.md")
    }
}
