import Foundation
import Testing
@testable import ZettyServer

@Suite(.serialized) struct ServerHibernationTests {
    private let projectID = "1A0A0A0A-1111-4222-8333-444444444444"
    private let pane = "1B0B0B0B-1111-4222-8333-444444444444"
    private var serverID: String { projectID.lowercased().replacingOccurrences(of: "-", with: "") }

    /// A switched project with one pane, the app's own, so the server
    /// starts nothing until it is woken.
    private func importProject(_ socket: String) throws {
        let tab: [String: Any] = ["id": "1D0D0D0D-1111-4222-8333-444444444444", "title": "",
                                  "layout": ["root": ["leaf": ["_0": ["id": pane, "workingDir": "/tmp"]]]]]
        let project: [String: Any] = [
            "id": projectID, "name": "switched", "rootPath": "/tmp",
            "sessions": [["id": "1E0E0E0E-1111-4222-8333-444444444444", "title": "switched", "tabs": [tab]]]]
        try ServerProjects.importProject(socket: socket, project: project,
                                         elsewhere: [pane: ["kind": "app"]], timeout: 5)
    }

    private func hibernated(_ socket: String) throws -> Bool? {
        let reply = try ServerConnection(socket: socket, client: "test").request(["type": "get_workspace"])
        let projects = (reply["workspace"] as? [String: Any])?["projects"] as? [[String: Any]] ?? []
        return projects.first?["hibernated"] as? Bool
    }

    private func waitFor(_ what: String, _ check: () throws -> Bool) throws {
        let deadline = Date() + 10
        while Date() < deadline {
            if try check() { return }
            Thread.sleep(forTimeInterval: 0.1)
        }
        Issue.record("timed out waiting for \(what)")
    }

    @Test func hibernateWithoutHandoffsPutsAwayAndWakeBringsItBack() throws {
        let s = try ServerFixture(); defer { s.stop() }
        try importProject(s.serverSocket)
        try ServerHibernation.ownHibernation(socket: s.serverSocket, timeout: 5)
        let answer = try ServerHibernation.hibernate(socket: s.serverSocket, project: serverID,
                                                     handoff: false, own: nil, timeout: 5)
        #expect(answer.compacting == 0)
        #expect(answer.own == nil)
        try waitFor("the put-away") { try hibernated(s.serverSocket) == true }

        let woke = try ServerHibernation.wake(socket: s.serverSocket, project: serverID, mode: "shell", timeout: 5)
        #expect(woke == 0)
        #expect(try hibernated(s.serverSocket) == false)
    }

    @Test func aWakeOfAnAwakeProjectThrowsTheServersWords() throws {
        let s = try ServerFixture(); defer { s.stop() }
        try importProject(s.serverSocket)
        let error = #expect(throws: ServerError.self) {
            _ = try ServerHibernation.wake(socket: s.serverSocket, project: serverID, mode: "resume", timeout: 5)
        }
        #expect(error?.message.contains("is not hibernated") == true, "\(String(describing: error))")
    }

    @Test func aProjectWithNoRecordsListsNone() throws {
        let s = try ServerFixture(); defer { s.stop() }
        try importProject(s.serverSocket)
        #expect(try ServerHibernation.handoffs(socket: s.serverSocket, project: serverID, timeout: 5).isEmpty)
    }

    @Test func deletingAHandoffThatIsNotThereIsNotFound() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let error = #expect(throws: ServerError.self) {
            try ServerHibernation.deleteHandoff(socket: s.serverSocket, pane: serverID, timeout: 5)
        }
        #expect(error?.code == "not_found", "\(String(describing: error))")
    }

    /// The chooser's take of a waiting handoff, on the wire: one that is not
    /// there is not found (zettyd's tests take a real one).
    @Test func takingAHandoffThatIsNotThereIsNotFound() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let error = #expect(throws: ServerError.self) {
            _ = try ServerHibernation.takeHandoff(socket: s.serverSocket, pane: serverID, account: nil, timeout: 5)
        }
        #expect(error?.code == "not_found", "\(String(describing: error))")
    }

    /// zettyd reads the config file itself; only a zettyd from before that
    /// (its `settings` has no `from_file`) still needs the app's copy.
    @Test func settingsArePushedOnlyToAServerThatDoesNotReadTheFile() throws {
        let s = try ServerFixture(); defer { s.stop() }
        // No config file in its home yet: it has nothing to read.
        #expect(try ServerHibernation.needsSettingsPush(socket: s.serverSocket, timeout: 5) == true)
        let config = s.dir + "/home/.config/zetty"
        try FileManager.default.createDirectory(atPath: config, withIntermediateDirectories: true)
        try "hibernate-after = 2h\n".write(toFile: config + "/config", atomically: true, encoding: .utf8)
        #expect(try ServerHibernation.needsSettingsPush(socket: s.serverSocket, timeout: 5) == false)
        let old = try ScriptedServer(replies: [["type": "settings", "values": [String: String](), "app": false]])
        defer { old.stop() }
        #expect(try ServerHibernation.needsSettingsPush(socket: old.socket, timeout: 5) == true)
        #expect(old.request?["type"] as? String == "get_settings")
    }

    @Test func useIsReportedOnTheReportersOwnConnection() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let reporter = ServerUseReporter(socket: s.serverSocket)
        defer { reporter.stop() }
        #expect(reporter.reportNow(onScreen: [serverID], used: [serverID]))
    }

    @Test func cancellingWithNothingPreparingIsAnAnswer() throws {
        let s = try ServerFixture(); defer { s.stop() }
        try importProject(s.serverSocket)
        try ServerHibernation.cancel(socket: s.serverSocket, project: serverID, timeout: 5)
    }
}
