import Foundation
import Testing
@testable import ZettyServer

/// The app's scratch panes on the server (agent-core plan, Task 25).
@Suite(.serialized) struct ServerScratchTests {
    private func projects(_ socket: String) throws -> [[String: Any]] {
        let reply = try ServerConnection(socket: socket, client: "test").request(["type": "get_workspace"])
        return (reply["workspace"] as? [String: Any])?["projects"] as? [[String: Any]] ?? []
    }

    @Test func makeAnswersZettydsScratchProjectAndPane() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let made = try ServerScratch.make(socket: s.serverSocket, owner: "app-token", timeout: 5)
        let project = try #require(try projects(s.serverSocket).first { $0["id"] as? String == made.project })
        #expect(project["scratch"] as? Bool == true)
        #expect(made.project != made.pane)
    }

    @Test func clearRemovesEveryScratchProject() throws {
        let s = try ServerFixture(); defer { s.stop() }
        _ = try ServerScratch.make(socket: s.serverSocket, owner: nil, timeout: 5)
        try ServerScratch.clear(socket: s.serverSocket, force: true, timeout: 5)
        #expect(try projects(s.serverSocket).allSatisfy { $0["scratch"] as? Bool != true })
    }
}
