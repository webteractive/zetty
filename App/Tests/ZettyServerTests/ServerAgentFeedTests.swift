import Foundation
import Testing
@testable import ZettyServer

/// What the app hears from zettyd about its agents, through a real server.
@Suite(.serialized) struct ServerAgentFeedTests {
    /// A server project with one server-owned pane: (project, pane).
    private func onePane(_ conn: ServerConnection) throws -> (String, String) {
        let made = try conn.request(["type": "edit", "edit": [
            "type": "new_project", "name": "p", "root": "/tmp", "preserve": true]])
        let project = (made["applied"] as? [String: Any])?["project"] as? String ?? ""
        let tab = try conn.request(["type": "edit", "edit": [
            "type": "new_tab", "project": project, "cwd": "/tmp", "owner": "server"]])
        let created = ((tab["applied"] as? [String: Any])?["created"] as? [[String: Any]])?.first
        return (project, created?["id"] as? String ?? "")
    }

    /// Waits up to `seconds` for an update that `match` accepts.
    private func waitFor(_ updates: Updates, seconds: TimeInterval = 10,
                         _ match: (ServerAgentFeed.Update) -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(seconds)
        while Date() < deadline {
            if updates.all.contains(where: match) { return true }
            usleep(50_000)
        }
        return false
    }

    @Test func aStatusPushReachesTheFeed() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let conn = try s.connect()
        let (_, pane) = try onePane(conn)
        let updates = Updates()
        let feed = ServerAgentFeed(socket: s.serverSocket, client: "test") { updates.add($0) }
        defer { feed.stop() }
        #expect(waitFor(updates) { if case .workspace = $0 { true } else { false } }, "subscribed")

        let reply = try conn.request(["type": "agent_report", "report": [
            "pane": pane, "harness": "claude", "state": "running",
            "at": Date().timeIntervalSince1970, "session": "conv-1", "cwd": "/tmp", "config": ""]])
        #expect(reply["type"] as? String == "reported", "\(reply)")
        #expect(waitFor(updates) {
            if case .status(pane, let agent?) = $0 { agent.state == "running" && agent.harness == "claude" } else { false }
        }, "\(updates.all)")
    }

    /// A feed opened after the report (the app relaunched while zettyd
    /// kept running) still hears what the board holds.
    @Test func aNewFeedHearsTheStatusesAlreadyOnTheBoard() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let conn = try s.connect()
        let (_, pane) = try onePane(conn)
        let reply = try conn.request(["type": "agent_report", "report": [
            "pane": pane, "harness": "claude", "state": "idle",
            "at": Date().timeIntervalSince1970, "session": "conv-1", "cwd": "/tmp", "config": ""]])
        #expect(reply["type"] as? String == "reported", "\(reply)")

        let updates = Updates()
        let feed = ServerAgentFeed(socket: s.serverSocket, client: "test") { updates.add($0) }
        defer { feed.stop() }
        #expect(waitFor(updates) {
            if case .status(pane, let agent?) = $0 { agent.state == "idle" } else { false }
        }, "\(updates.all)")
    }

    @Test func aHibernatedProjectReachesTheFeed() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let conn = try s.connect()
        let (project, pane) = try onePane(conn)
        let updates = Updates()
        let feed = ServerAgentFeed(socket: s.serverSocket, client: "test") { updates.add($0) }
        defer { feed.stop() }
        #expect(waitFor(updates) {
            if case .workspace(_, let projects) = $0 { projects.contains { $0.id == project && !$0.hibernated } } else { false }
        }, "awake first")

        let reply = try conn.request(["type": "hibernate", "project": project, "handoff": false])
        #expect(reply["type"] as? String == "hibernating", "\(reply)")
        #expect(waitFor(updates) {
            if case .workspace(_, let projects) = $0 {
                projects.contains { $0.id == project && $0.hibernated && $0.panes.contains(pane) }
            } else { false }
        }, "\(updates.all)")
    }

    @Test func aStoppedFeedDeliversNothingMore() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let conn = try s.connect()
        let (_, pane) = try onePane(conn)
        let updates = Updates()
        let feed = ServerAgentFeed(socket: s.serverSocket, client: "test") { updates.add($0) }
        #expect(waitFor(updates) { if case .workspace = $0 { true } else { false } })
        feed.stop()
        let seen = updates.all.count
        _ = try conn.request(["type": "agent_report", "report": [
            "pane": pane, "harness": "claude", "state": "running",
            "at": Date().timeIntervalSince1970, "session": "conv-1", "cwd": "/tmp", "config": ""]])
        usleep(500_000)
        #expect(updates.all.count == seen)
    }
}

private final class Updates: @unchecked Sendable {
    private let lock = NSLock()
    private var seen: [ServerAgentFeed.Update] = []
    func add(_ u: ServerAgentFeed.Update) { lock.lock(); seen.append(u); lock.unlock() }
    var all: [ServerAgentFeed.Update] { lock.lock(); defer { lock.unlock() }; return seen }
}
