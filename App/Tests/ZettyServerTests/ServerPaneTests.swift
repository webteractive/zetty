import Foundation
import Testing
@testable import ZettyServer

@Suite(.serialized) struct ServerPaneTests {
    private func open(_ s: ServerFixture, _ name: String, env: [String: String] = [:], events: Events) throws -> ServerStream {
        try ServerPane.open(socket: s.serverSocket, name: name, cwd: "/tmp", env: env, cols: 80, rows: 24) {
            events.add($0)
        }
    }

    @Test func openCreatesThenReattaches() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let first = Events()
        let stream = try open(s, "p-aaaaaaaaaaaa", events: first)
        #expect(stream.input(Data("echo first-$((1+1))\r".utf8)))
        #expect(first.wait { $0.output.contains("first-2") }, "\(first.output)")
        stream.close()

        let again = Events()
        let back = try open(s, "p-aaaaaaaaaaaa", events: again)
        defer { back.close() }
        #expect(again.wait { $0.output.contains("first-2") }, "\(again.output)")
        #expect(try ServerPane.sessions(socket: s.serverSocket).filter { $0 == "p-aaaaaaaaaaaa" }.count == 1)
    }

    @Test func openPassesTheEnvironment() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let events = Events()
        let stream = try open(s, "p-bbbbbbbbbbbb", env: ["ZETTY_SURFACE": "x1"], events: events)
        defer { stream.close() }
        #expect(stream.input(Data("echo got-$ZETTY_SURFACE\r".utf8)))
        #expect(events.wait { $0.output.contains("got-x1") }, "\(events.output)")
    }

    @Test func captureReadsTheScreen() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let events = Events()
        let stream = try open(s, "p-cccccccccccc", events: events)
        defer { stream.close() }
        #expect(stream.input(Data("echo cap-$((40+2))\r".utf8)))
        #expect(events.wait { $0.output.contains("cap-42") })
        let text = try ServerPane.capture(socket: s.serverSocket, name: "p-cccccccccccc", vt: false)
        #expect(text.contains("cap-42"), "\(text)")
    }

    @Test func killEndsTheSession() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let events = Events()
        try open(s, "p-dddddddddddd", events: events).close()
        #expect(try ServerPane.sessions(socket: s.serverSocket).contains("p-dddddddddddd"))
        ServerPane.kill(socket: s.serverSocket, names: ["p-dddddddddddd"])
        let deadline = Date().addingTimeInterval(5)
        while try ServerPane.sessions(socket: s.serverSocket).contains("p-dddddddddddd"), Date() < deadline {
            usleep(50_000)
        }
        #expect(try !ServerPane.sessions(socket: s.serverSocket).contains("p-dddddddddddd"))
        ServerPane.kill(socket: s.serverSocket, names: ["p-dddddddddddd"])
    }

    @Test func workspaceSessionsListsServerOwnedPanes() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let conn = try s.connect()
        let project = try conn.request(["type": "edit", "edit": [
            "type": "new_project", "name": "p", "root": "/tmp", "preserve": true]])
        let id = ((project["applied"] as? [String: Any])?["project"] as? String) ?? ""
        let tab = try conn.request(["type": "edit", "edit": [
            "type": "new_tab", "project": id, "cwd": "/tmp", "owner": "server"]])
        let created = ((tab["applied"] as? [String: Any])?["created"] as? [[String: Any]])?.first
        let session = created?["session"] as? String ?? "?"
        try open(s, "p-eeeeeeeeeeee", events: Events()).close()

        let owned = try ServerPane.workspaceSessions(socket: s.serverSocket)
        #expect(owned.contains(session), "\(owned) \(tab)")
        #expect(!owned.contains("p-eeeeeeeeeeee"))
    }

    /// Typing without attaching: what ⟳ and the handoffs do to a pane.
    @Test func sendTypesIntoTheSession() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let events = Events()
        let stream = try open(s, "p-eeeeeeeeeeee", events: events)
        defer { stream.close() }
        #expect(events.wait { !$0.output.isEmpty })
        #expect(ServerPane.send(socket: s.serverSocket, name: "p-eeeeeeeeeeee",
                                data: Data("echo sent-$((6*7))\r".utf8), timeout: 2))
        #expect(events.wait { $0.output.contains("sent-42") }, "\(events.output)")
    }

    /// A server that is gone answers no within the caller's timeout.
    @Test func sendToAStoppedServerReturnsWithinItsTimeout() throws {
        let s = try ServerFixture()
        s.stop()
        let start = Date()
        #expect(!ServerPane.send(socket: s.serverSocket, name: "p-ffffffffffff", data: Data("x".utf8), timeout: 0.5))
        #expect(Date().timeIntervalSince(start) < 1.5)
        #expect(throws: (any Error).self) {
            try ServerPane.capture(socket: s.serverSocket, name: "p-ffffffffffff", vt: false, timeout: 0.5)
        }
    }

    /// The app names the program (its own shell): the server's default is
    /// only for a create that names none.
    @Test func openRunsTheGivenCommand() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let events = Events()
        let stream = try ServerPane.open(
            socket: s.serverSocket, name: "p-121212121212", cwd: "/tmp",
            command: ["/bin/sh", "-c", "echo given-$((40+2)); exec /bin/sh"], env: [:], cols: 80, rows: 24
        ) { events.add($0) }
        defer { stream.close() }
        #expect(events.wait { $0.output.contains("given-42") }, "\(events.output)")
    }

    /// A server that is alive but not answering (stopped, wedged) must not
    /// hold a screen read past the caller's timeout: hello included.
    @Test func captureFromAStalledServerKeepsToItsTimeout() throws {
        let s = try ServerFixture(); defer { kill(s.process.processIdentifier, SIGCONT); s.stop() }
        kill(s.process.processIdentifier, SIGSTOP)
        let start = Date()
        #expect(throws: (any Error).self) {
            try ServerPane.capture(socket: s.serverSocket, name: "p-131313131313", vt: false, timeout: 0.5)
        }
        #expect(Date().timeIntervalSince(start) < 1.5, "took \(Date().timeIntervalSince(start)) s")
        let sendStart = Date()
        #expect(!ServerPane.send(socket: s.serverSocket, name: "p-131313131313", data: Data("x".utf8), timeout: 0.5))
        #expect(Date().timeIntervalSince(sendStart) < 1.5)
    }
}
