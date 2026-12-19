import Foundation
import Testing
@testable import ZettyServer

@Suite(.serialized) struct ServerAppLinkTests {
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
        defer { link.close() }
        let asked = ask(s.serverSocket, "focus", argv: ["--pane", "ab12"])
        let call = try link.next()
        #expect(call.verb == "focus")
        #expect(call.argv == ["--pane", "ab12"])
        #expect(call.cwd == "/tmp")
        #expect(call.origin == "local")
        #expect(link.reply(call.id, output: "focused\n", error: nil))
        let answer = try await asked.value
        #expect(answer["type"] as? String == "app_done")
        #expect(answer["output"] as? String == "focused\n")
    }

    @Test func interruptEndsNext() async throws {
        let s = try ServerFixture(); defer { s.stop() }
        let link = try ServerAppLink(socket: s.serverSocket)
        defer { link.close() }
        let waiting = Task.detached { try link.next() }
        try await Task.sleep(for: .milliseconds(300))
        link.interrupt()
        await #expect(throws: ServerError.self) { try await waiting.value }
    }

    @Test func aSecondAppIsRefused() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let first = try ServerAppLink(socket: s.serverSocket)
        defer { first.close() }
        #expect(throws: ServerError.self) { try ServerAppLink(socket: s.serverSocket) }
    }
}
