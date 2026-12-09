import Foundation
import Testing
@testable import ZettyCore

private let sA = UUID(uuidString: "6A1D0B2C-0000-4000-8000-00000000000A")!
private let sB = UUID(uuidString: "6A1D0B2C-0000-4000-8000-00000000000B")!
private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

private func checkpoint(boot: String?, surfaces: [UUID] = [sA, sB]) -> RestartRecovery.Manifest {
    RestartRecovery.Manifest(
        version: RestartRecovery.currentVersion,
        writtenAt: t0,
        entries: surfaces.map {
            .init(surface: $0, snapshot: nil, agent: .claude, agentSession: "s-\($0.uuidString.prefix(4))", agentCwd: "/p")
        },
        bootSession: boot)
}

private func name(_ id: UUID) -> String { SessionPersistence.sessionName(for: id) }

@Test func noCheckpointIsOrdinary() {
    #expect(RecoveryCheckpoint.decide(checkpoint: nil, currentBootSession: "B1",
                                      liveSessions: [], workspaceModifiedAt: nil) == .ordinary)
}

@Test func differentBootIsUncleanReboot() {
    #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: "B1"), currentBootSession: "B2",
                                      liveSessions: nil, workspaceModifiedAt: nil) == .uncleanReboot)
}

@Test func sameBootAllNamedSessionsGoneIsSessionsDied() {
    #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: "B1"), currentBootSession: "B1",
                                      liveSessions: ["zetty-unrelated"], workspaceModifiedAt: nil) == .sessionsDied)
}

@Test func sameBootWithAnyLiveSessionIsOrdinary() {
    #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: "B1"), currentBootSession: "B1",
                                      liveSessions: [name(sA)], workspaceModifiedAt: nil) == .ordinary)
}

@Test func incompleteScanNeverTriggersSessionsDied() {
    #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: "B1"), currentBootSession: "B1",
                                      liveSessions: nil, workspaceModifiedAt: nil) == .ordinary)
}

@Test func checkpointWithNoEntriesNeverTriggersSessionsDied() {
    #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: "B1", surfaces: []), currentBootSession: "B1",
                                      liveSessions: [], workspaceModifiedAt: nil) == .ordinary)
}

@Test func missingBootFieldFallsThroughToSessionCheck() {
    #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: nil, surfaces: [sA]), currentBootSession: "B1",
                                      liveSessions: [], workspaceModifiedAt: nil) == .sessionsDied)
    #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: nil, surfaces: [sA]), currentBootSession: "B1",
                                      liveSessions: [name(sA)], workspaceModifiedAt: nil) == .ordinary)
    #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: "B1", surfaces: [sA]), currentBootSession: nil,
                                      liveSessions: [name(sA)], workspaceModifiedAt: nil) == .ordinary)
}

@Test func workspaceSavedWellAfterCheckpointIsStale() {
    #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: "B1"), currentBootSession: "B2",
                                      liveSessions: nil, workspaceModifiedAt: t0.addingTimeInterval(301)) == .stale)
    #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: "B1"), currentBootSession: "B2",
                                      liveSessions: nil, workspaceModifiedAt: t0.addingTimeInterval(299)) == .uncleanReboot)
}

@Test func sessionNamesCoverEveryEntry() {
    #expect(RecoveryCheckpoint.sessionNames(in: checkpoint(boot: nil)) == [name(sA), name(sB)])
}

@Test func bootSessionRoundTripsAndOldFilesDecode() throws {
    let data = try #require(checkpoint(boot: "B1").encoded())
    #expect(RestartRecovery.Manifest.decode(data)?.bootSession == "B1")
    let old = Data("""
    {"version":1,"writtenAt":"2027-01-15T08:00:00Z","entries":[]}
    """.utf8)
    let decoded = try #require(RestartRecovery.Manifest.decode(old))
    #expect(decoded.bootSession == nil)
}

@Test func makeCarriesBootSession() {
    let m = RestartRecovery.Manifest.make(surfaces: [], snapshots: [:], agentStates: [:], now: t0, bootSession: "B9")
    #expect(m.bootSession == "B9")
}

@Test func garbageCheckpointDecodesAsNil() {
    #expect(RestartRecovery.Manifest.decode(Data()) == nil)
    #expect(RestartRecovery.Manifest.decode(Data("{\"vers".utf8)) == nil)
}

@Test func checkpointSnapshotNameDiffersFromShutdownName() {
    #expect(RestartRecovery.checkpointSnapshotFileName(for: sA) == name(sA) + ".ckpt.vt")
    #expect(RestartRecovery.checkpointSnapshotFileName(for: sA) != RestartRecovery.snapshotFileName(for: sA))
}

@Test func dedupeSkipsUnchangedBytes() {
    var deduper = SnapshotDeduper()
    let d1 = Data("hello".utf8)
    let first = deduper.needsWrite(d1, for: sA)
    let same = deduper.needsWrite(d1, for: sA)
    let changed = deduper.needsWrite(Data("hello!".utf8), for: sA)
    let otherPane = deduper.needsWrite(d1, for: sB)
    deduper.forget(except: [])
    let afterForget = deduper.needsWrite(d1, for: sA)
    #expect(first)
    #expect(!same)
    #expect(changed)
    #expect(otherPane)
    #expect(afterForget)
}

@Test func dedupeForgetKeepsListedSurfaces() {
    var deduper = SnapshotDeduper()
    let d = Data("x".utf8)
    _ = deduper.needsWrite(d, for: sA)
    _ = deduper.needsWrite(d, for: sB)
    deduper.forget(except: [sA])
    let kept = deduper.needsWrite(d, for: sA)
    let forgotten = deduper.needsWrite(d, for: sB)
    #expect(!kept)
    #expect(forgotten)
}

// MARK: - Final review fixes

private func entry(_ id: UUID, unpreserved: Bool? = nil) -> RestartRecovery.Entry {
    .init(surface: id, snapshot: nil, agent: .claude, agentSession: "s-\(id.uuidString.prefix(4))",
          agentCwd: "/p", unpreserved: unpreserved)
}

private func manifest(_ entries: [RestartRecovery.Entry], boot: String?) -> RestartRecovery.Manifest {
    RestartRecovery.Manifest(version: RestartRecovery.currentVersion, writtenAt: t0, entries: entries, bootSession: boot)
}

/// A pane whose project does not preserve sessions never has a zmx session,
/// so its absence at launch says nothing: an ordinary ⌘Q ended it.
@Test func sameBootWithOnlyUnpreservedPanesIsOrdinary() {
    #expect(RecoveryCheckpoint.decide(checkpoint: manifest([entry(sA, unpreserved: true)], boot: "B1"),
                                      currentBootSession: "B1", liveSessions: [],
                                      workspaceModifiedAt: nil) == .ordinary)
}

@Test func sessionsDiedJudgesOnlyPreservedPanes() {
    // A distinct 8-digit prefix: sA and sB share one session name.
    let cp = manifest([entry(sA), entry(sC, unpreserved: true)], boot: "B1")
    #expect(RecoveryCheckpoint.decide(checkpoint: cp, currentBootSession: "B1",
                                      liveSessions: [name(sC)], workspaceModifiedAt: nil) == .sessionsDied)
    #expect(RecoveryCheckpoint.decide(checkpoint: cp, currentBootSession: "B1",
                                      liveSessions: [name(sA)], workspaceModifiedAt: nil) == .ordinary)
}

/// A reboot ends every pane, preserved or not, so unpreserved agents resume
/// after one, as they do after a clean restart.
@Test func unpreservedPanesStillRecoverAfterAnUncleanReboot() {
    #expect(RecoveryCheckpoint.decide(checkpoint: manifest([entry(sA, unpreserved: true)], boot: "B1"),
                                      currentBootSession: "B2", liveSessions: [],
                                      workspaceModifiedAt: nil) == .uncleanReboot)
}

@Test func unpreservedFlagRoundTripsAndIsLeftOutForPreservedPanes() throws {
    let m = manifest([entry(sA, unpreserved: true), entry(sB)], boot: "B1")
    let data = try #require(m.encoded())
    #expect(RestartRecovery.Manifest.decode(data) == m)
    let text = try #require(String(data: data, encoding: .utf8))
    #expect(text.components(separatedBy: "\"unpreserved\"").count == 2)   // once, for sA only
}

@Test func manifestMakeMarksUnpreservedPanes() {
    let m = RestartRecovery.Manifest.make(
        surfaces: [sA, sB], snapshots: [sA: "/snap"],
        agentStates: [sB: AgentState(kind: .claude, session: AgentSession(id: "x", cwd: "/p"))],
        now: t0, unpreserved: [sB])
    #expect(m.entries.map(\.unpreserved) == [nil, true])
}

/// After a recovery the applied checkpoint is written back under the new boot
/// once the panes are up, so a second power cut minutes later still recovers.
@Test func restampedKeepsTheEntriesUnderTheNewBootAndTime() {
    let cp = manifest([entry(sA), entry(sB, unpreserved: true)], boot: "B1")
    let later = t0.addingTimeInterval(86_400)
    let r = cp.restamped(now: later, bootSession: "B2")
    #expect(r.entries == cp.entries)
    #expect(r.writtenAt == later)
    #expect(r.bootSession == "B2")
    #expect(RecoveryCheckpoint.decide(checkpoint: r, currentBootSession: "B2",
                                      liveSessions: [name(sA)], workspaceModifiedAt: nil) == .ordinary)
}

/// A pass checks its token before each capture and before writing, so stop()
/// and discard() cut it short instead of waiting out every capture.
@Test func passTokenStaysCurrentUntilTheGenerationAdvances() {
    let generation = CheckpointGeneration()
    let token = generation.current
    #expect(generation.isCurrent(token))
    generation.advance()
    #expect(!generation.isCurrent(token))
    #expect(generation.isCurrent(generation.current))
}

/// Recovery renames a checkpoint capture to its own file, so the writer's next
/// capture (to the `.ckpt.vt` name) can never replace or delete a replay still
/// waiting for its pane.
@Test func recoveryFileNameDiffersFromTheCheckpointCapture() {
    let session = SessionPersistence.sessionName(for: sA)
    #expect(RecoveryCheckpoint.recoveryFileName(forCheckpointFile: "\(session).ckpt.vt") == "\(session).vt")
    #expect(RecoveryCheckpoint.recoveryFileName(forCheckpointFile: "\(session).vt") == nil)
}

@Test func replacingSnapshotKeepsEverythingElse() {
    let e = RestartRecovery.Entry(surface: sA, snapshot: "/a.ckpt.vt", agent: .codex, agentSession: "t",
                                  agentCwd: "/p", agentAccount: "acct", unpreserved: true)
    let r = e.replacingSnapshot("/a.vt")
    #expect(r.snapshot == "/a.vt")
    #expect(r == RestartRecovery.Entry(surface: sA, snapshot: "/a.vt", agent: .codex, agentSession: "t",
                                       agentCwd: "/p", agentAccount: "acct", unpreserved: true))
}

// MARK: - Carrying the checkpoint across an ordinary launch

private let sC = UUID(uuidString: "7B2E1C3D-0000-4000-8000-00000000000C")!

private func withSnapshots(_ pairs: [(UUID, String?, Bool?)], boot: String? = "B1") -> RestartRecovery.Manifest {
    RestartRecovery.Manifest(
        version: RestartRecovery.currentVersion, writtenAt: t0,
        entries: pairs.map { .init(surface: $0.0, snapshot: $0.1, agent: nil, agentSession: nil,
                                   agentCwd: nil, unpreserved: $0.2) },
        bootSession: boot)
}

@Test func carriedOverDropsOnlyTheCapturesThatAreGone() {
    let previous = withSnapshots([(sA, "/s/a.ckpt.vt", nil), (sB, "/s/b.ckpt.vt", nil), (sC, nil, nil)])
    let carried = RecoveryCheckpoint.carriedOver(previous, fileExists: { $0 == "/s/a.ckpt.vt" })
    #expect(carried.entries.map(\.surface) == [sA, sB, sC])
    #expect(carried.entries.map(\.snapshot) == ["/s/a.ckpt.vt", nil, nil])
    #expect(carried.writtenAt == previous.writtenAt)
    #expect(carried.bootSession == previous.bootSession)
}

@Test func pendingReplaysAreRecoveryCapturesOfPanesWithNoLiveSession() {
    let previous = withSnapshots([
        (sA, "/s/\(name(sA)).vt", nil),          // waiting for its pane: replay
        (sB, "/s/\(name(sB)).ckpt.vt", nil),     // an ordinary capture: not a pending replay
        (sC, "/s/\(name(sC)).vt", nil),          // its session is live: replayed already
    ])
    let pending = RecoveryCheckpoint.pendingReplays(
        in: previous, liveSessions: [name(sC)], fileExists: { _ in true })
    #expect(pending == [sA: "/s/\(name(sA)).vt"])
}

@Test func pendingReplaysNeedTheFileAndACompleteScan() {
    let previous = withSnapshots([(sA, "/s/\(name(sA)).vt", nil)])
    #expect(RecoveryCheckpoint.pendingReplays(in: previous, liveSessions: [], fileExists: { _ in false }).isEmpty)
    // An incomplete scan finds no sessions; replaying then would print an old
    // screen into a pane whose session is in fact alive.
    #expect(RecoveryCheckpoint.pendingReplays(in: previous, liveSessions: nil, fileExists: { _ in true }).isEmpty)
}

@Test func pendingReplaysSkipUnpreservedPanes() {
    let previous = withSnapshots([(sA, "/s/\(name(sA)).vt", true)])
    #expect(RecoveryCheckpoint.pendingReplays(in: previous, liveSessions: [], fileExists: { _ in true }).isEmpty)
}

// MARK: - Backing off lookups that find nothing

@Test func aLookupIsDueUntilItMisses() {
    var backoff = LookupBackoff()
    #expect(backoff.isDue(sA, key: "claude|/p", now: t0))
    backoff.recordMiss(sA, key: "claude|/p", now: t0)
    #expect(!backoff.isDue(sA, key: "claude|/p", now: t0.addingTimeInterval(59)))
    #expect(backoff.isDue(sA, key: "claude|/p", now: t0.addingTimeInterval(60)))
}

@Test func repeatedMissesWaitLongerUpToTheCap() {
    var backoff = LookupBackoff()
    var now = t0
    var waits: [TimeInterval] = []
    for _ in 0..<7 {
        backoff.recordMiss(sA, key: "k", now: now)
        var wait: TimeInterval = 0
        while !backoff.isDue(sA, key: "k", now: now.addingTimeInterval(wait)) { wait += 1 }
        waits.append(wait)
        now = now.addingTimeInterval(wait)
    }
    #expect(waits == [60, 120, 240, 480, 900, 900, 900])
}

@Test func aNewAgentOrDirectoryIsLookedUpAtOnce() {
    var backoff = LookupBackoff()
    backoff.recordMiss(sA, key: "claude|/p", now: t0)
    #expect(backoff.isDue(sA, key: "codex|/p", now: t0))
    #expect(backoff.isDue(sA, key: "claude|/q", now: t0))
    #expect(!backoff.isDue(sA, key: "claude|/p", now: t0))
}

@Test func forgettingAPaneClearsItsMisses() {
    var backoff = LookupBackoff()
    backoff.recordMiss(sA, key: "k", now: t0)
    backoff.recordMiss(sB, key: "k", now: t0)
    backoff.forget(except: [sB])
    #expect(backoff.isDue(sA, key: "k", now: t0))
    #expect(!backoff.isDue(sB, key: "k", now: t0))
}

// MARK: - The launch scan, end to end into the decision

@Test func aFailedScanAtLaunchNeverReadsAsAllSessionsGone() {
    let ps = "    9     1     9 Ss   ??    0:00.01  1200 /x/zmx attach \(name(sA))\n"
    // ps failed, or the socket folder could not be listed: incomplete.
    for scan in [ZmxDaemons.launchScan(psOutput: nil, socketNames: [name(sA)]),
                 ZmxDaemons.launchScan(psOutput: ps, socketNames: nil)] {
        #expect(scan == nil)
        #expect(RecoveryCheckpoint.decide(checkpoint: checkpoint(boot: "B1"), currentBootSession: "B1",
                                          liveSessions: scan, workspaceModifiedAt: nil) == .ordinary)
    }
}

/// Recovery writes the checkpoint back under the new boot at once instead of
/// deleting it. A launch that hangs before any pane spawns (force quit at
/// boot) then leaves it for the next launch, which recovers again; once any
/// recovered session is alive the next launch is ordinary, so no resume is
/// typed into a live agent.
@Test func aCheckpointWrittenBackAtRecoveryRecoversAgainOnlyIfNothingCameUp() {
    let previousBoot = checkpoint(boot: "B1")
    #expect(RecoveryCheckpoint.decide(checkpoint: previousBoot, currentBootSession: "B2",
                                      liveSessions: [], workspaceModifiedAt: nil) == .uncleanReboot)
    let writtenBack = previousBoot.restamped(now: t0.addingTimeInterval(3600), bootSession: "B2")
    #expect(RecoveryCheckpoint.decide(checkpoint: writtenBack, currentBootSession: "B2",
                                      liveSessions: [], workspaceModifiedAt: nil) == .sessionsDied)
    #expect(RecoveryCheckpoint.decide(checkpoint: writtenBack, currentBootSession: "B2",
                                      liveSessions: [name(sA)], workspaceModifiedAt: nil) == .ordinary)
}
