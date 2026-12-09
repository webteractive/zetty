import Foundation
import Testing
@testable import ZettyCore

private let p1 = UUID(uuidString: "5F0C2A1E-0000-4000-8000-000000000001")!
private let p2 = UUID(uuidString: "5F0C2A1E-0000-4000-8000-000000000002")!
private let p3 = UUID(uuidString: "5F0C2A1E-0000-4000-8000-000000000003")!

// MARK: - Claude slug

@Test func claudeSlugReplacesSeparatorsAndSpaces() {
    #expect(AgentSessionStore.claudeProjectSlug(forCwd: "/Users/g/AI/zetty") == "-Users-g-AI-zetty")
    // A space is slugged exactly like a separator (verified against the real store).
    #expect(AgentSessionStore.claudeProjectSlug(forCwd: "/Users/g/NL Generator") == "-Users-g-NL-Generator")
    // Dashes survive; dots and underscores become dashes.
    #expect(AgentSessionStore.claudeProjectSlug(forCwd: "/Users/g/AI/nl-generator") == "-Users-g-AI-nl-generator")
    #expect(AgentSessionStore.claudeProjectSlug(forCwd: "/Users/g/.config/my_app") == "-Users-g--config-my-app")
}

@Test func transcriptFileNameYieldsItsSessionID() {
    #expect(AgentSessionStore.sessionID(fromTranscriptFileName: "c26b5353-80ff-4e4f-a205-641dbb99eeaa.jsonl")
            == "c26b5353-80ff-4e4f-a205-641dbb99eeaa")
    #expect(AgentSessionStore.sessionID(fromTranscriptFileName: "notes.txt") == nil)
    #expect(AgentSessionStore.sessionID(fromTranscriptFileName: ".jsonl") == nil)
    // A name that would not be shell-safe is refused, so it can never reach a command.
    #expect(AgentSessionStore.sessionID(fromTranscriptFileName: "a'; rm -rf ~.jsonl") == nil)
}

@Test func transcriptLineYieldsRecordedCwdForValidatingTheSlugGuess() {
    let line = #"{"type":"user","cwd":"/Users/g/AI/zetty","sessionId":"abc"}"#
    #expect(AgentSessionStore.cwd(fromTranscriptLine: line) == "/Users/g/AI/zetty")
    // Lines without a cwd (e.g. Claude's `last-prompt` entry) simply yield nil.
    #expect(AgentSessionStore.cwd(fromTranscriptLine: #"{"sessionId":"abc","type":"last-prompt"}"#) == nil)
    #expect(AgentSessionStore.cwd(fromTranscriptLine: "not json") == nil)
    #expect(AgentSessionStore.cwd(fromTranscriptLine: "") == nil)
}

// MARK: - Codex

@Test func codexRolloutFirstLineYieldsIDAndCwd() {
    let line = #"{"timestamp":"2026-09-04T11:38:06Z","payload":{"id":"0199b42a-2c17-7241-873c-4e45a8a26e16","cwd":"/Users/g/Herd/bundyv3","cli_version":"0.42.0"}}"#
    let rollout = AgentSessionStore.codexRollout(fromFirstLine: line)
    #expect(rollout?.id == "0199b42a-2c17-7241-873c-4e45a8a26e16")
    #expect(rollout?.cwd == "/Users/g/Herd/bundyv3")
}

@Test func codexRolloutRejectsIncompleteOrUnsafeLines() {
    #expect(AgentSessionStore.codexRollout(fromFirstLine: #"{"payload":{"id":"abc"}}"#) == nil)          // no cwd
    #expect(AgentSessionStore.codexRollout(fromFirstLine: #"{"payload":{"cwd":"/p"}}"#) == nil)          // no id
    #expect(AgentSessionStore.codexRollout(fromFirstLine: #"{"id":"abc","cwd":"/p"}"#) == nil)           // not under payload
    #expect(AgentSessionStore.codexRollout(fromFirstLine: #"{"payload":{"id":"a b","cwd":"/p"}}"#) == nil)  // unsafe id
    #expect(AgentSessionStore.codexRollout(fromFirstLine: "garbage") == nil)
}

// MARK: - Assignment

@Test func assignHandsNewestCandidateToEachPaneInOrder() {
    let got = AgentSessionStore.assign(panes: [p1, p2], candidates: ["newest", "older", "oldest"])
    #expect(got == [p1: "newest", p2: "older"])
}

@Test func assignNeverRepeatsAConversationAndStopsWhenCandidatesRunOut() {
    let got = AgentSessionStore.assign(panes: [p1, p2, p3], candidates: ["only"])
    #expect(got == [p1: "only"])   // p2/p3 get nothing rather than a duplicate
}

@Test func assignSkipsSessionsAlreadyClaimedByAHook() {
    // p1's id came from its hook; the guess for p2 must not reuse it.
    let got = AgentSessionStore.assign(panes: [p2], candidates: ["hook-owned", "free"],
                                       excluding: ["hook-owned"])
    #expect(got == [p2: "free"])
}

@Test func assignWithNoPanesOrNoCandidatesYieldsNothing() {
    #expect(AgentSessionStore.assign(panes: [], candidates: ["a"]).isEmpty)
    #expect(AgentSessionStore.assign(panes: [p1], candidates: []).isEmpty)
    #expect(AgentSessionStore.assign(panes: [p1], candidates: ["a"], excluding: ["a"]).isEmpty)
}

// MARK: - Symlinked working directories

@Test func aSymlinkedCwdAlsoMatchesItsPhysicalPath() {
    // A project opened as /tmp/w: the pane says /tmp/w, while Claude records
    // getcwd(3)'s /private/tmp/w (and files it under that path's slug).
    #expect(AgentSessionStore.recordedCwdCandidates(forPaneCwd: "/tmp/w", physical: "/private/tmp/w")
            == ["/tmp/w", "/private/tmp/w"])
    #expect(AgentSessionStore.recordedCwdCandidates(forPaneCwd: "/p", physical: "/p") == ["/p"])
    #expect(AgentSessionStore.recordedCwdCandidates(forPaneCwd: "/p", physical: nil) == ["/p"])
}

@Test func physicalPathResolvesSymlinksWithoutStrippingPrivate() throws {
    let base = FileManager.default.temporaryDirectory
        .appendingPathComponent("physical-\(UUID().uuidString)", isDirectory: true)
    let real = base.appendingPathComponent("real", isDirectory: true)
    let link = base.appendingPathComponent("link")
    try FileManager.default.createDirectory(at: real, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: base) }
    try FileManager.default.createSymbolicLink(at: link, withDestinationURL: real)
    let resolved = try #require(PhysicalPath.resolve(link.path))
    #expect(resolved.hasSuffix("/real"))
    #expect(resolved == PhysicalPath.resolve(real.path))
    #if os(macOS)
    // The temporary directory lives under /var, itself a link to /private/var;
    // Foundation's resolvingSymlinksInPath would hand back the /var form.
    #expect(resolved.hasPrefix("/private/"))
    #endif
    #expect(PhysicalPath.resolve(base.appendingPathComponent("missing").path) == nil)
}

// MARK: - Reading a capped slice of a transcript

/// The lookup reads only the head of a transcript (64 KB for Claude, 256 KB
/// for Codex). A cut that lands inside a multi-byte character must not make
/// the whole slice unreadable: strict UTF-8 decoding returned nil there, and
/// the session was never found.
@Test func aSliceCutInsideAMultiByteCharacterStillYieldsItsLines() throws {
    let first = #"{"type":"user","cwd":"/Users/me/Code/café"}"#
    let second = #"{"type":"assistant","text":"héllo wörld"}"#
    let whole = Data((first + "\n" + second + "\n").utf8)
    // Cut one byte into the "é" of "héllo", leaving half a character.
    let cut = try #require(whole.range(of: Data("é".utf8), in: (first.utf8.count + 1)..<whole.count))
    let slice = whole.prefix(cut.lowerBound + 1)
    #expect(String(data: slice, encoding: .utf8) == nil)   // why it matters
    let lines = AgentSessionStore.lines(inSlice: slice, limit: 40)
    #expect(lines.first == first)
    #expect(AgentSessionStore.cwd(fromTranscriptLine: lines[0]) == "/Users/me/Code/café")
}

@Test func sliceLinesStopAtTheLimitAndSkipBlankLines() {
    let slice = Data("a\n\nb\nc\n".utf8)
    #expect(AgentSessionStore.lines(inSlice: slice, limit: 2) == ["a", "b"])
    #expect(AgentSessionStore.lines(inSlice: Data(), limit: 2).isEmpty)
}

@Test func aConversationFileIsRecognisedByItsSessionID() {
    let id = "6aea6b55-7ef2-49dc-b4ae-f5c19157b72b"
    #expect(AgentSessionStore.isConversationFile("\(id).jsonl", agent: .claude, sessionID: id))
    #expect(!AgentSessionStore.isConversationFile("x\(id).jsonl", agent: .claude, sessionID: id))
    #expect(!AgentSessionStore.isConversationFile("\(id).jsonl.bak", agent: .claude, sessionID: id))
    #expect(AgentSessionStore.isConversationFile("rollout-2026-12-01T10-00-00-\(id).jsonl",
                                                 agent: .codex, sessionID: id))
    #expect(!AgentSessionStore.isConversationFile("rollout-2026-12-01T10-00-00-x\(id).jsonl",
                                                  agent: .codex, sessionID: id))
    #expect(!AgentSessionStore.isConversationFile("\(id).jsonl", agent: .gemini, sessionID: id))
}
