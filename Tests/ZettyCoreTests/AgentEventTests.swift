import Foundation
import Testing
@testable import ZettyCore

@Test func agentEventParsesWellFormedLine() {
    let e = AgentEvent.parse(line: #"{"cwd":"/Users/me/proj","agent":"claude","event":"needsAttention"}"#)
    #expect(e == AgentEvent(cwd: "/Users/me/proj", agent: .claude, event: .needsAttention))
    #expect(e?.hookEvent == .needsAttention)
}

@Test func agentEventMapsFriendlyEventAliases() {
    #expect(AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"Notification"}"#)?.event == .needsAttention)
    #expect(AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"Stop"}"#)?.event == .idle)
    #expect(AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"PostToolUse"}"#)?.event == .running)
    #expect(AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"SessionEnd"}"#)?.event == .ended)
}

@Test func agentEventEndedHasNoHookEvent() {
    #expect(AgentEvent.parse(line: #"{"cwd":"/x","agent":"codex","event":"ended"}"#)?.hookEvent == nil)
}

@Test func agentEventResolvesAgentByBinaryName() {
    // "OpenCode" isn't an AgentKind raw value but resolves via the registry.
    #expect(AgentEvent.parse(line: #"{"cwd":"/x","agent":"OpenCode","event":"running"}"#)?.agent == .opencode)
}

@Test func agentEventRejectsMalformedOrUnknown() {
    #expect(AgentEvent.parse(line: "not json") == nil)
    #expect(AgentEvent.parse(line: #"{"cwd":"/x","agent":"vim","event":"running"}"#) == nil)   // unknown agent
    #expect(AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"nope"}"#) == nil)    // unknown event
    #expect(AgentEvent.parse(line: #"{"agent":"claude","event":"running"}"#) == nil)            // missing cwd
}

// MARK: - Surface + session fields (restart recovery)

@Test func agentEventLegacyThreeFieldLineHasNoSurfaceOrSession() {
    let e = AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"idle"}"#)
    #expect(e?.surface == nil)
    #expect(e?.session == nil)
}

@Test func agentEventParsesSurfaceAndSession() {
    let e = AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"running","surface":"5F0C2A1E-0000-4000-8000-000000000001","session":"8d1e2b6c-aaaa-4bbb-8ccc-000000000002"}"#)
    #expect(e?.surface == UUID(uuidString: "5F0C2A1E-0000-4000-8000-000000000001"))
    #expect(e?.session == "8d1e2b6c-aaaa-4bbb-8ccc-000000000002")
}

@Test func agentEventDropsMalformedSurfaceButKeepsLine() {
    let e = AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"running","surface":"not-a-uuid"}"#)
    #expect(e != nil)
    #expect(e?.surface == nil)
}

@Test func agentEventDropsSessionWithForbiddenCharacters() {
    // Read back from a file and later typed into a shell: must be inert by construction.
    let e = AgentEvent.parse(line: #"{"cwd":"/x","agent":"codex","event":"idle","session":"abc'; rm -rf ~"}"#)
    #expect(e != nil)
    #expect(e?.session == nil)
    #expect(AgentEvent.isValidSessionID("019a-b.c_D") == true)
    #expect(AgentEvent.isValidSessionID("") == false)
    #expect(AgentEvent.isValidSessionID(String(repeating: "a", count: 129)) == false)
}

@Test func agentEventKeepsAMissingConfigDistinctFromAnEmptyOne() {
    let old = AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"idle"}"#)
    let unset = AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"idle","config":""}"#)
    let set = AgentEvent.parse(line: #"{"cwd":"/x","agent":"claude","event":"idle","config":"/a/b"}"#)
    #expect(old?.configDirectory == nil)
    #expect(unset?.configDirectory == "")
    #expect(set?.configDirectory == "/a/b")
}

@Test func parsesFractionalTimestamp() {
    let line = #"{"cwd": "/p", "agent": "claude", "event": "idle", "ts": 1794726712.125}"#
    #expect(AgentEvent.parse(line: line)?.at == 1794726712.125)
    #expect(AgentEvent.parse(line: #"{"cwd": "/p", "agent": "claude", "event": "idle"}"#)?.at == nil)
}

@Test func reportFromLegacyLineIsOldest() throws {
    let event = try #require(AgentEvent.parse(line: #"{"cwd": "/p", "agent": "claude", "event": "running"}"#))
    #expect(event.report().at == 0)
}

@Test func reportCarriesSourceStateTimeAndSession() throws {
    let line = #"{"cwd": "/p", "agent": "codex", "event": "needsAttention", "ts": 12.5, "session": "s-1"}"#
    let event = try #require(AgentEvent.parse(line: line))
    #expect(event.report() == AgentReport(source: .hook, agent: .codex, state: .needsAttention, at: 12.5,
                                          session: AgentSession(id: "s-1", cwd: "/p")))
}

@Test func parsesTheLoopAToolEventCameFrom() throws {
    let tool = try #require(AgentEvent.parse(line: #"{"cwd": "/p", "agent": "claude", "event": "running", "ts": 5, "loop": "agent-a"}"#))
    #expect(tool.report().loop == "agent-a")
    let legacy = try #require(AgentEvent.parse(line: #"{"cwd": "/p", "agent": "claude", "event": "running"}"#))
    #expect(legacy.report().loop == nil)
}

// Typed after `--resume`, an id starting with `-` is read as a flag: Claude's
// `--resume [id]` takes its value optionally (commit security review).
@Test func aSessionIDNeverStartsWithADash() {
    for bad in ["--dangerously-skip-permissions", "--dangerously-bypass-approvals-and-sandbox", "-x", ".hidden", "_x"] {
        #expect(AgentEvent.isValidSessionID(bad) == false, "\(bad)")
    }
    #expect(AgentEvent.isValidSessionID("0b5e7c1a-1111-4222-8333-444455556666"))
}
