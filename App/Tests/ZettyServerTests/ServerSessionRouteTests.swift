import Foundation
import Testing
@testable import ZettyServer

/// The route answers zmx's per-session calls for the app's server panes,
/// named as their zmx session would be.
@Suite(.serialized) struct ServerSessionRouteTests {
    private func session(_ s: ServerFixture, _ name: String) throws -> ServerStream {
        try ServerPane.open(socket: s.serverSocket, name: name, cwd: "/tmp", env: [:], cols: 80, rows: 24) { _ in }
    }

    private func route(_ s: ServerFixture, _ pairs: [(String, String)]) -> ServerSessionRoute {
        let route = ServerSessionRoute()
        route.configure(socket: s.serverSocket)
        for (zmx, server) in pairs { route.register(zmxName: zmx, serverName: server) }
        return route
    }

    private func wait(_ seconds: Double = 5, until test: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(seconds)
        while !test() {
            if Date() > deadline { return false }
            usleep(20_000)
        }
        return true
    }

    /// The pid each live session's file names is its program: a shell.
    @Test func holderPIDsNameEachLiveSessionsProgram() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let stream = try session(s, "p-111111111111"); defer { stream.close() }
        var pids: [String: Int32] = [:]
        #expect(wait { pids = ServerPane.holderPIDs(socket: s.serverSocket); return pids["p-111111111111"] != nil })
        let pid = try #require(pids["p-111111111111"])
        #expect(kill(pid, 0) == 0)
        let ps = Process()
        ps.executableURL = URL(fileURLWithPath: "/bin/ps")
        ps.arguments = ["-o", "comm=", "-p", "\(pid)"]
        let out = Pipe(); ps.standardOutput = out
        try ps.run(); ps.waitUntilExit()
        let comm = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        #expect(comm.hasSuffix("sh\n"), "\(comm)")
        #expect(ServerPane.holderPIDs(socket: "/nonexistent/zettyd.sock").isEmpty)
    }

    /// A zmx pane's name never reaches the server.
    @Test func anUnregisteredNameIsNotRouted() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let route = route(s, [("zetty-11111111", "p-111111111111")])
        #expect(!route.owns("zetty-deadbeef"))
        let start = Date()
        #expect(!route.send("zetty-deadbeef", text: "x", timeout: 2))
        #expect(route.history("zetty-deadbeef", vt: false, timeout: 2) == nil)
        #expect(Date().timeIntervalSince(start) < 0.05)
    }

    @Test func aRegisteredPaneIsTypedIntoAndRead() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let stream = try session(s, "p-222222222222"); defer { stream.close() }
        let route = route(s, [("zetty-22222222", "p-222222222222")])
        #expect(route.owns("zetty-22222222"))
        #expect(route.send("zetty-22222222", text: "echo routed-$((40+2))\r", timeout: 2))
        #expect(wait {
            route.history("zetty-22222222", vt: false, timeout: 2)
                .map { String(decoding: $0, as: UTF8.self).contains("routed-42") } ?? false
        })
        #expect(route.history("zetty-22222222", vt: true, timeout: 2)?.isEmpty == false)
    }

    @Test func sessionPIDsAreKeyedByTheZmxName() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let stream = try session(s, "p-333333333333"); defer { stream.close() }
        let route = route(s, [("zetty-33333333", "p-333333333333"), ("zetty-44444444", "p-444444444444")])
        var pids: [String: Int32] = [:]
        #expect(wait { pids = route.sessionPIDs(); return !pids.isEmpty })
        #expect(Set(pids.keys) == ["zetty-33333333"])
        #expect(pids["zetty-33333333"] == ServerPane.holderPIDs(socket: s.serverSocket)["p-333333333333"])
    }

    /// A closed pane: its session ends before the call returns (after a
    /// Codex in it was stopped through the route), and the route goes.
    @Test func endEndsTheSessionThenForgetsIt() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let stream = try session(s, "p-999999999999"); defer { stream.close() }
        let route = route(s, [("zetty-99999999", "p-999999999999"), ("zetty-aaaaaaaa", "p-aaaaaaaaaaaa")])
        #expect(wait { !route.sessionPIDs().isEmpty })
        route.end(["zetty-99999999", "zetty-unknown"])
        #expect(!route.owns("zetty-99999999"))
        #expect(route.owns("zetty-aaaaaaaa"))
        #expect(wait { ServerPane.holderPIDs(socket: s.serverSocket)["p-999999999999"] == nil })
    }

    /// Hibernate's teardown: a wake right after must not find the session.
    @Test func killAndWaitReturnsOnceTheHolderIsGone() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let stream = try session(s, "p-555555555555"); defer { stream.close() }
        let route = route(s, [("zetty-55555555", "p-555555555555")])
        #expect(wait { !route.sessionPIDs().isEmpty })
        let start = Date()
        route.killAndWait(["zetty-55555555"], timeout: 5)
        #expect(ServerPane.holderPIDs(socket: s.serverSocket)["p-555555555555"] == nil)
        #expect(Date().timeIntervalSince(start) < 4)
    }

    /// A pane closed while zettyd is off or restarting still ends its
    /// program: the kill goes to the holder itself.
    @Test func aKillWhileTheServerIsDownEndsTheHolder() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let stream = try session(s, "p-777777777777"); defer { stream.close() }
        #expect(wait { ServerPane.holderPIDs(socket: s.serverSocket)["p-777777777777"] != nil })
        s.process.terminate(); s.process.waitUntilExit()
        ServerPane.kill(socket: s.serverSocket, names: ["p-777777777777"])
        #expect(wait { ServerPane.holderPIDs(socket: s.serverSocket)["p-777777777777"] == nil })
    }

    /// Hibernate while zettyd is down: the teardown still ends the session,
    /// so a later wake starts a fresh one rather than attaching to the old
    /// one, where a handoff's resume would land in a running agent.
    @Test func killAndWaitEndsASessionWhileTheServerIsDown() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let stream = try session(s, "p-888888888888"); defer { stream.close() }
        let route = route(s, [("zetty-88888888", "p-888888888888")])
        #expect(wait { !route.sessionPIDs().isEmpty })
        s.process.terminate(); s.process.waitUntilExit()
        let start = Date()
        route.killAndWait(["zetty-88888888"], timeout: 5)
        #expect(ServerPane.holderPIDs(socket: s.serverSocket)["p-888888888888"] == nil)
        #expect(Date().timeIntervalSince(start) < 4)
    }

    /// A zettyd that accepts but never answers costs a kill its timeout,
    /// once, not 65 s a name: the rest go to the holders directly.
    @Test func aKillToAServerThatDoesNotAnswerKeepsToItsTimeout() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let a = try session(s, "p-bbbbbbbbbbbb"); defer { a.close() }
        let b = try session(s, "p-cccccccccccc"); defer { b.close() }
        #expect(wait { ServerPane.holderPIDs(socket: s.serverSocket).count == 2 })
        let server = s.process.processIdentifier
        kill(server, SIGSTOP)
        defer { kill(server, SIGCONT) }
        let start = Date()
        ServerPane.kill(socket: s.serverSocket, names: ["p-bbbbbbbbbbbb", "p-cccccccccccc"], timeout: 0.5)
        #expect(Date().timeIntervalSince(start) < 2)
        #expect(wait { ServerPane.holderPIDs(socket: s.serverSocket).isEmpty })
    }

    @Test func killAndWaitGivesUpAtItsTimeout() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let stream = try session(s, "p-666666666666"); defer { stream.close() }
        let route = route(s, [("zetty-66666666", "p-666666666666")])
        #expect(wait { !route.sessionPIDs().isEmpty })
        // Nothing can end it: zettyd is gone and the holder is stopped, so
        // the kill sent to it directly waits on a hello it never answers.
        let file = s.dir + "/server/holders/p-666666666666.json"
        let info = try JSONSerialization.jsonObject(with: try Data(contentsOf: URL(fileURLWithPath: file)))
        let holder = try #require((info as? [String: Any])?["holder_pid"] as? Int32)
        s.process.terminate(); s.process.waitUntilExit()
        kill(holder, SIGSTOP)
        defer { kill(holder, SIGCONT) }
        let start = Date()
        route.killAndWait(["zetty-66666666"], timeout: 0.5)
        #expect(Date().timeIntervalSince(start) < 1.0)
        #expect(ServerPane.holderPIDs(socket: s.serverSocket)["p-666666666666"] != nil)
    }

    /// A file naming a dead holder, one without its socket, or one that is
    /// not JSON is no live session.
    @Test func holderPIDsSkipDeadAndBrokenFiles() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("hp-\(UUID().uuidString.prefix(8))")
        let holders = root.appendingPathComponent("holders")
        try FileManager.default.createDirectory(at: holders, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        func holder(_ name: String, pid: Int32, socket: Bool) throws {
            try Data(#"{"name":"\#(name)","holder_pid":\#(pid),"child_pid":7}"#.utf8)
                .write(to: holders.appendingPathComponent("\(name).json"))
            if socket { try Data().write(to: holders.appendingPathComponent("\(name).sock")) }
        }
        try holder("p-aaaaaaaaaaaa", pid: getpid(), socket: true)
        try holder("p-bbbbbbbbbbbb", pid: 999_999, socket: true)
        try holder("p-cccccccccccc", pid: getpid(), socket: false)
        try Data("not json".utf8).write(to: holders.appendingPathComponent("p-dddddddddddd.json"))
        #expect(ServerPane.holderPIDs(socket: root.appendingPathComponent("zettyd.sock").path) == ["p-aaaaaaaaaaaa": 7])
    }
}
