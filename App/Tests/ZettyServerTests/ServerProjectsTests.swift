import Foundation
import Testing
@testable import ZettyServer

@Suite(.serialized) struct ServerProjectsTests {
    private let projectID = "0A0A0A0A-1111-4222-8333-444444444444"
    private let paneA = "0B0B0B0B-1111-4222-8333-444444444444"
    private let paneB = "0C0C0C0C-1111-4222-8333-444444444444"

    private func tab(_ id: String, _ pane: String) -> [String: Any] {
        ["id": id, "title": "", "layout": ["root": ["leaf": ["_0": ["id": pane, "workingDir": "/tmp"]]]]]
    }

    /// An app project with one tab per pane, all panes the app's own so the
    /// server starts nothing.
    private func project(_ panes: [String]) -> [String: Any] {
        let tabs = panes.enumerated().map { i, pane in tab("0D0D0D0D-1111-4222-8333-44444444444\(i)", pane) }
        return ["id": projectID, "name": "switched", "rootPath": "/tmp",
                "sessions": [["id": "0E0E0E0E-1111-4222-8333-444444444444", "title": "switched", "tabs": tabs]]]
    }

    private func marks(_ panes: [String]) -> [String: [String: String]] {
        Dictionary(uniqueKeysWithValues: panes.map { ($0, ["kind": "app"]) })
    }

    private func projects(_ socket: String) throws -> [[String: Any]] {
        let reply = try ServerConnection(socket: socket, client: "test").request(["type": "get_workspace"])
        return (reply["workspace"] as? [String: Any])?["projects"] as? [[String: Any]] ?? []
    }

    @Test func importReplaceAndReleaseRoundTrip() throws {
        let s = try ServerFixture(); defer { s.stop() }
        try ServerProjects.importProject(socket: s.serverSocket, project: project([paneA, paneB]),
                                         elsewhere: marks([paneA, paneB]), timeout: 5)
        #expect((try projects(s.serverSocket).first?["tabs"] as? [Any])?.count == 2)

        try ServerProjects.replace(socket: s.serverSocket, project: project([paneA]),
                                   elsewhere: marks([paneA]), timeout: 5)
        #expect((try projects(s.serverSocket).first?["tabs"] as? [Any])?.count == 1)

        let back = try ServerProjects.release(socket: s.serverSocket, project: UUID(uuidString: projectID)!, timeout: 5)
        let tabs = (back["sessions"] as? [[String: Any]])?.first?["tabs"] as? [Any]
        #expect(tabs?.count == 1)
        #expect(try projects(s.serverSocket).isEmpty)
    }

    @Test func replaceOfAnUnknownProjectThrowsTheServersError() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let error = #expect(throws: ServerError.self) {
            try ServerProjects.replace(socket: s.serverSocket, project: project([paneA]),
                                       elsewhere: marks([paneA]), timeout: 5)
        }
        #expect(error?.code == "not_found", "\(String(describing: error))")
    }

    @Test func importToAStoppedServerIsUnreachable() throws {
        let s = try ServerFixture()
        let socket = s.serverSocket
        s.stop()
        #expect(throws: ServerUnreachable.self) {
            try ServerProjects.importProject(socket: socket, project: project([paneA]),
                                             elsewhere: marks([paneA]), timeout: 1)
        }
    }
}
