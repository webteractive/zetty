import Foundation
import Testing
@testable import ZettyServer

extension ServerAppLink {
    /// The next window verb (these tests send no Other Macs callers).
    func nextCall() throws -> Call {
        while true {
            if case .call(let call) = try next() { return call }
        }
    }
}

@Suite(.serialized) struct ServerAppLinkTests {
    /// An `app_incoming` frame: the caller's id, address and node (raw).
    @Test func anIncomingFrameIsRead() throws {
        let frame = #"{"type":"app_incoming","id":7,"address":"192.0.2.11","peer":{"host_name":"zetty-two"}}"#
        guard case .incoming(let incoming)? = ServerAppLink.event(json: frame) else {
            Issue.record("not read as a caller"); return
        }
        #expect(incoming.id == 7)
        #expect(incoming.address == "192.0.2.11")
        let peer = try JSONSerialization.jsonObject(with: try #require(incoming.peer)) as? [String: Any]
        #expect(peer?["host_name"] as? String == "zetty-two")
        #expect(ServerAppLink.event(json: #"{"type":"app_incoming","address":"x"}"#) == nil, "no id")
    }

    /// Asks the server for `verb` as `zetty-rs` would, on its own thread.
    private func ask(_ socket: String, _ verb: String, argv: [String]) -> Task<[String: Any], Error> {
        Task.detached {
            try ServerConnection(socket: socket, client: "test")
                .request(["type": "app_request", "verb": verb, "args": ["argv": argv, "cwd": "/tmp"]])
        }
    }

    @Test func aCallArrivesAndItsReplyReachesTheCaller() async throws {
        let s = try ServerFixture(); defer { s.stop() }
        let link = try ServerAppLink(socket: s.serverSocket)
        defer { link.interrupt() }
        let asked = ask(s.serverSocket, "focus", argv: ["--pane", "ab12"])
        let call = try link.nextCall()
        #expect(call.verb == "focus")
        #expect(call.argv == ["--pane", "ab12"])
        #expect(call.cwd == "/tmp")
        #expect(call.origin == "local")
        #expect(link.reply(call.id, output: "focused\n", error: nil))
        let answer = try await asked.value
        #expect(answer["type"] as? String == "app_done")
        #expect(answer["output"] as? String == "focused\n")
    }

    /// The app's `zetty` exiting 2 (usage) is the caller's usage error, so
    /// `zetty-rs` exits 2 as the app's command does.
    @Test func aUsageErrorKeepsItsStatus() async throws {
        let s = try ServerFixture(); defer { s.stop() }
        let link = try ServerAppLink(socket: s.serverSocket)
        defer { link.interrupt() }
        let asked = ask(s.serverSocket, "tiles", argv: ["--nope"])
        let call = try link.nextCall()
        #expect(link.reply(call.id, output: "", error: "unknown flag --nope", status: 2))
        let answer = try await asked.value
        #expect(answer["type"] as? String == "error")
        #expect(answer["code"] as? String == "usage")
    }

    /// argv that is not all strings is refused at once, never run bare
    /// (`zetty view` with no arguments): the caller is answered and the
    /// link goes on to the next call.
    @Test func argvThatIsNotStringsIsRefused() async throws {
        let s = try ServerFixture(); defer { s.stop() }
        let link = try ServerAppLink(socket: s.serverSocket)
        defer { link.interrupt() }
        let waiting = Task.detached { try link.nextCall() }
        let bad = try await Task.detached {
            try ServerConnection(socket: s.serverSocket, client: "test", timeout: 10)
                .request(["type": "app_request", "verb": "view", "args": ["argv": [1, "x"]]])
        }.value
        #expect(bad["type"] as? String == "error", "\(bad)")
        #expect((bad["message"] as? String ?? "").contains("argv"), "\(bad)")
        let asked = ask(s.serverSocket, "focus", argv: ["--pane", "ab12"])
        let call = try await waiting.value
        #expect(call.verb == "focus")
        link.reply(call.id, output: "", error: nil)
        _ = try await asked.value
    }

    @Test func interruptEndsNext() async throws {
        let s = try ServerFixture(); defer { s.stop() }
        let link = try ServerAppLink(socket: s.serverSocket)
        defer { link.interrupt() }
        let waiting = Task.detached { try link.nextCall() }
        try await Task.sleep(for: .milliseconds(300))
        link.interrupt()
        await #expect(throws: ServerError.self) { try await waiting.value }
    }

    @Test func aSecondAppIsRefused() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let first = try ServerAppLink(socket: s.serverSocket)
        defer { first.interrupt() }
        #expect(throws: ServerError.self) { try ServerAppLink(socket: s.serverSocket) }
    }
}
