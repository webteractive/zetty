import Foundation
import Testing
@testable import ZettyServer

/// A real zettyd from Derived/server (scripts/build-server.sh) in a private
/// directory, with its own home and `/bin/sh` for shells. `stop()` ends it and
/// every holder it started.
final class ServerFixture {
    let dir: String
    let process = Process()

    init() throws {
        let repo = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let bin = repo.appendingPathComponent("Derived/server")
        // Short: the socket path must fit sun_path.
        var template = Array("/tmp/zst-XXXXXX".utf8CString)
        guard mkdtemp(&template) != nil else { throw ServerError(message: "mkdtemp failed") }
        dir = String(cString: template)
        let home = dir + "/home"
        try FileManager.default.createDirectory(
            atPath: home, withIntermediateDirectories: false,
            attributes: [.posixPermissions: 0o700])
        process.executableURL = bin.appendingPathComponent("zettyd")
        process.arguments = ["serve", "--holder", bin.appendingPathComponent("zetty-holder").path]
        process.environment = [
            "ZETTY_SERVER_DIR": dir + "/server",
            "HOME": home,
            "SHELL": "/bin/sh",
            "PATH": "/usr/bin:/bin",
        ]
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        let deadline = Date().addingTimeInterval(5)
        while (try? ServerConnection(socket: serverSocket, client: "test")) == nil {
            if Date() > deadline { stop(); throw ServerError(message: "zettyd did not start") }
            usleep(20_000)
        }
    }

    // The server's socket lives under ZETTY_SERVER_DIR.
    var serverSocket: String { dir + "/server/zettyd.sock" }

    /// Ends zettyd and waits for it by polling, not `waitUntilExit()`: that
    /// waits on the calling thread's run loop, and on a Swift Testing thread
    /// the wake-up can be missed, which once hung the suite for hours with
    /// zettyd long gone. A zettyd still up after 5 s is killed.
    func endServer() {
        process.terminate()
        let deadline = Date().addingTimeInterval(5)
        while process.isRunning && Date() < deadline { usleep(10_000) }
        guard process.isRunning else { return }
        kill(process.processIdentifier, SIGKILL)
        while process.isRunning { usleep(10_000) }
    }

    func stop() {
        endServer()
        let holders = dir + "/server/holders"
        for name in (try? FileManager.default.contentsOfDirectory(atPath: holders)) ?? []
        where name.hasSuffix(".json") {
            guard let data = FileManager.default.contents(atPath: holders + "/" + name),
                  let info = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            else { continue }
            if let child = info["child_pid"] as? Int32 { kill(-child, SIGKILL) }
            if let holder = info["holder_pid"] as? Int32 { kill(holder, SIGKILL) }
        }
        try? FileManager.default.removeItem(atPath: dir)
    }

    func connect() throws -> ServerConnection {
        try ServerConnection(socket: serverSocket, client: "test")
    }

    /// Starts a session named `name` running `command`.
    func create(_ name: String, _ command: [String]) throws {
        let reply = try connect().request([
            "type": "create", "name": name, "cwd": "/tmp", "command": command,
            "env": [] as [Any], "cols": 80, "rows": 24,
        ])
        #expect(reply["type"] as? String == "created", "\(reply)")
    }
}

/// Collects a stream's events for a test to wait on.
final class Events: @unchecked Sendable {
    private let lock = NSLock()
    private var events: [ServerEvent] = []

    func add(_ e: ServerEvent) { lock.lock(); events.append(e); lock.unlock() }
    var all: [ServerEvent] { lock.lock(); defer { lock.unlock() }; return events }
    var count: Int { all.count }
    var output: String {
        all.compactMap { if case .output(let d) = $0 { String(decoding: d, as: UTF8.self) } else { nil } }
            .joined()
    }

    /// Waits up to `seconds` for `test` to hold.
    func wait(_ seconds: Double = 5, until test: (Events) -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(seconds)
        while !test(self) {
            if Date() > deadline { return false }
            usleep(20_000)
        }
        return true
    }
}

@Suite(.serialized) struct ServerClientTests {
    @Test func protocolRangeIsReported() {
        #expect(ServerConnection.protocolRange.contains("1"))
    }

    @Test func aMissingServerSaysWhy() {
        #expect {
            _ = try ServerConnection(socket: "/tmp/zst-none/nope.sock", client: "test")
        } throws: { ($0 as? ServerError)?.message.contains("cannot reach") == true }
    }

    @Test func requestListsSessions() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let reply = try s.connect().request(["type": "list"])
        #expect(reply["type"] as? String == "sessions")
    }

    @Test func badJSONIsAnError() throws {
        let s = try ServerFixture(); defer { s.stop() }
        #expect {
            _ = try s.connect().request("{")
        } throws: { ($0 as? ServerError)?.message.contains("not a message") == true }
    }

    /// A value JSON cannot carry is an error, not an Objective-C exception
    /// that ends the app.
    @Test func aMessageJSONCannotCarryThrows() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let conn = try s.connect()
        #expect {
            _ = try conn.request(["type": "list", "when": Date()])
        } throws: { ($0 as? ServerError)?.message.contains("not a message") == true }
        #expect {
            _ = try conn.request(["type": "list", "ratio": Double.nan])
        } throws: { ($0 as? ServerError)?.message.contains("not a message") == true }
        // Nothing was sent: the connection still works.
        #expect(try conn.request(["type": "list"])["type"] as? String == "sessions")
    }

    /// Any timeout is taken: infinite waits for ever, as 0 does; a negative
    /// or NaN one, too; a huge one does not overflow.
    @Test func anyTimeoutIsTaken() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let conn = try s.connect()
        #expect(conn.setTimeout(.infinity))
        #expect(conn.setTimeout(.nan))
        #expect(conn.setTimeout(-1))
        #expect(conn.setTimeout(1e300))
        #expect(conn.setTimeout(2))
        #expect(try conn.request(["type": "list"])["type"] as? String == "sessions")
    }

    @Test func attachShowsWhatTheSessionPrints() throws {
        let s = try ServerFixture(); defer { s.stop() }
        try s.create("ready", ["/bin/sh", "-c", "printf ready; exec sleep 30"])
        let events = Events()
        let stream = try ServerStream.attach(
            socket: s.serverSocket, client: "test", session: "ready", cols: 80, rows: 24
        ) { events.add($0) }
        defer { stream.close() }
        #expect(events.wait { $0.output.contains("ready") }, "\(events.all)")
    }

    @Test func inputReachesTheSession() throws {
        let s = try ServerFixture(); defer { s.stop() }
        try s.create("cat", ["/bin/cat"])
        let events = Events()
        let stream = try ServerStream.attach(
            socket: s.serverSocket, client: "test", session: "cat", cols: 80, rows: 24
        ) { events.add($0) }
        defer { stream.close() }
        #expect(stream.input(Data("ping\r".utf8)))
        #expect(events.wait { $0.output.components(separatedBy: "ping").count >= 3 }, "\(events.output)")
    }

    @Test func subscribeDeliversTheWorkspace() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let events = Events()
        let stream = try ServerStream.subscribe(socket: s.serverSocket, client: "test") { events.add($0) }
        defer { stream.close() }
        #expect(events.wait { $0.count > 0 })
        guard case .control(let json) = events.all.first else {
            Issue.record("first event: \(events.all)"); return
        }
        let msg = try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any]
        #expect(msg?["type"] as? String == "workspace_changed")
    }

    @Test func noEventAfterClose() throws {
        let s = try ServerFixture(); defer { s.stop() }
        try s.create("ticks", ["/bin/sh", "-c", "while :; do echo tick; sleep 0.05; done"])
        let events = Events()
        let stream = try ServerStream.attach(
            socket: s.serverSocket, client: "test", session: "ticks", cols: 80, rows: 24
        ) { events.add($0) }
        #expect(events.wait { $0.output.contains("tick") })
        stream.close()
        let seen = events.count
        usleep(300_000)
        #expect(events.count == seen)
        stream.close()
    }

    #if DEBUG
    /// A close must wait for a call already inside the library: freeing the
    /// handle under it is a use-after-free. The hook (Debug builds only)
    /// holds `input` between taking the handle and calling into C while
    /// another thread closes.
    @Test func closeWaitsForACallInFlight() throws {
        let s = try ServerFixture(); defer { s.stop() }
        try s.create("cat", ["/bin/cat"])
        let stream = try ServerStream.attach(
            socket: s.serverSocket, client: "test", session: "cat", cols: 80, rows: 24
        ) { _ in }
        let entered = DispatchSemaphore(value: 0)
        stream.beforeCall = {
            entered.signal()
            usleep(400_000)
        }
        let done = DispatchSemaphore(value: 0)
        Thread.detachNewThread {
            _ = stream.input(Data("x".utf8))
            done.signal()
        }
        entered.wait()
        let start = Date()
        stream.close()
        let waited = Date().timeIntervalSince(start)
        #expect(waited > 0.3, "close returned after \(waited) s, while input was still in flight")
        #expect(done.wait(timeout: .now() + 2) == .success)
        #expect(!stream.input(Data("y".utf8)))
    }
    #endif
}

