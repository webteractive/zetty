import Testing
import Foundation
@testable import ZettyCore

private let zmxPane = UUID(uuidString: "1A2B3C4D-0000-4000-8000-000000000001")!
private let serverPane = UUID(uuidString: "2B3C4D5E-0000-4000-8000-000000000002")!

private func claude(_ status: AgentStatus, session: String? = "conv-1") -> AgentState {
    AgentState(kind: .claude, status: status, session: session.map { AgentSession(id: $0, cwd: "/w") })
}

@Test func aChangeReplacesThePanesState() {
    var snapshot = AgentStateSnapshot()
    snapshot.apply(AgentStateChange(pane: zmxPane, source: .zmx, state: claude(.running)))
    snapshot.apply(AgentStateChange(pane: zmxPane, source: .zmx, state: claude(.idle, session: "conv-2")))
    #expect(snapshot.status(zmxPane) == .idle)
    #expect(snapshot.kind(zmxPane) == .claude)
    #expect(snapshot.state(for: zmxPane).session?.id == "conv-2")
}

@Test func anEndedChangeClearsThePane() {
    var snapshot = AgentStateSnapshot()
    snapshot.apply(AgentStateChange(pane: zmxPane, source: .zmx, state: claude(.running)))
    snapshot.apply(AgentStateChange(pane: zmxPane, source: .zmx, state: nil))
    #expect(snapshot.status(zmxPane) == nil)
    #expect(snapshot.kind(zmxPane) == nil)
    #expect(snapshot.state(for: zmxPane) == AgentState())
}

@Test func serverAndZmxPanesKeepSeparateSources() {
    var snapshot = AgentStateSnapshot()
    snapshot.apply(AgentStateChange(pane: zmxPane, source: .zmx, state: claude(.running)))
    snapshot.apply(AgentStateChange(pane: serverPane, source: .server, state: claude(.needsAttention)))
    // The probe's prune knows only zmx panes: a server pane outlives it.
    snapshot.prune(source: .zmx, keeping: [])
    #expect(snapshot.status(zmxPane) == nil)
    #expect(snapshot.status(serverPane) == .needsAttention)
    // And the feed's prune never drops a zmx pane.
    snapshot.apply(AgentStateChange(pane: zmxPane, source: .zmx, state: claude(.idle)))
    snapshot.prune(source: .server, keeping: [])
    #expect(snapshot.status(zmxPane) == .idle)
    #expect(snapshot.status(serverPane) == nil)
}

/// A report crosses to the core as the board's own JSON: snake-case state,
/// the harness by name, the session's id and cwd apart.
@Test func aReportCrossesAsTheBoardsJSON() {
    var report = AgentReport(source: .mod, agent: .codex, state: .needsAttention, at: 12.5,
                             session: AgentSession(id: "s-1", cwd: "/w"), message: "Allow?")
    report.loop = "main"
    report.confirmedAt = 13
    let wire = report.wire(pane: zmxPane)
    #expect(wire["pane"] as? String == zmxPane.uuidString)
    #expect(wire["harness"] as? String == "codex")
    #expect(wire["state"] as? String == "needs_attention")
    #expect(wire["source"] as? String == "mod")
    #expect(wire["at"] as? Double == 12.5)
    #expect(wire["confirmed_at"] as? Double == 13)
    #expect(wire["session"] as? String == "s-1")
    #expect(wire["cwd"] as? String == "/w")
    #expect(wire["loop"] as? String == "main")
    #expect(wire["message"] as? String == "Allow?")
}

/// The board's agent back as the app's state; an unknown harness or an
/// ended agent is no agent.
@Test func aBoardAgentReadsAsTheAppsState() {
    #expect(AgentState(board: (harness: "claude", state: "needs_attention", session: "c", cwd: "/w"))
            == AgentState(kind: .claude, status: .needsAttention, session: AgentSession(id: "c", cwd: "/w")))
    #expect(AgentState(board: (harness: "claude", state: "idle", session: nil, cwd: nil))
            == AgentState(kind: .claude, status: .idle, session: nil))
    #expect(AgentState(board: (harness: "claude", state: "ended", session: "c", cwd: nil)) == nil)
    #expect(AgentState(board: (harness: "vim", state: "running", session: nil, cwd: nil)) == nil)
}

/// zettyd names a pane by the app's UUID without hyphens, lowercased.
@Test func aServerPaneIdReadsAsTheAppsUUID() {
    #expect(UUID(serverID: "1a2b3c4d00004000800000000000000a")
            == UUID(uuidString: "1A2B3C4D-0000-4000-8000-00000000000A"))
    #expect(UUID(serverID: "1A2B3C4D-0000-4000-8000-00000000000A")
            == UUID(uuidString: "1A2B3C4D-0000-4000-8000-00000000000A"))
    #expect(UUID(serverID: "1a2b3c4d") == nil)
    #expect(UUID(serverID: "zzzzzzzz00004000800000000000000a") == nil)
}

/// And back: what zettyd parses (32 lowercase hex, no hyphens).
@Test func aPaneIdIsWrittenAsZettydReadsIt() {
    let id = UUID(uuidString: "1A2B3C4D-0000-4000-8000-00000000000A")!
    #expect(id.serverID == "1a2b3c4d00004000800000000000000a")
    #expect(UUID(serverID: id.serverID) == id)
}
