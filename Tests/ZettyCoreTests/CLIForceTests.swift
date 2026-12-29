import Foundation
import Testing
@testable import ZettyCore

/// A destructive verb arriving over the socket must never wait on a dialog:
/// `scratch-clear` with a busy scratch once raised `NSAlert.runModal` on the
/// main thread and froze every zetty command until someone clicked. Busy panes
/// are refused with an error instead, and `--force` proceeds.

// MARK: - The gate

@Test func busyPanesAreRefusedWithTheirIdsAndTheWayOut() {
    let message = BusyPaneGate.refusal(
        busy: [.init(pane: "1e3aebe3", command: "claude"), .init(pane: "ab12cd34", command: "node")],
        force: false)
    #expect(message == "2 busy panes: 1e3aebe3 (claude), ab12cd34 (node) — pass --force to close them anyway")
}

@Test func oneBusyPaneReadsInTheSingular() {
    let message = BusyPaneGate.refusal(busy: [.init(pane: "1e3aebe3", command: "claude")], force: false)
    #expect(message == "1 busy pane: 1e3aebe3 (claude) — pass --force to close it anyway")
}

@Test func forceOrNothingBusyProceeds() {
    #expect(BusyPaneGate.refusal(busy: [.init(pane: "1e3aebe3", command: "claude")], force: true) == nil)
    #expect(BusyPaneGate.refusal(busy: [], force: false) == nil)
}

// MARK: - The CLI carries the flag

@Test func forceReachesTheRequestForEveryGatedVerb() {
    let cases: [([String], ControlRequest)] = [
        (["scratch-clear", "--force"], .scratchClear(force: true)),
        (["close", "--pane", "ab12", "--force"], .close(target: .pane("ab12"), wholeTab: false, force: true)),
        (["remove-project", "Foo", "--force"], .removeProject(name: "Foo", fetch: false, discard: false, force: true)),
        (["hibernate", "Foo", "--force"], .hibernateProject(name: "Foo", force: true)),
        (["hibernate", "--space", "Work", "--force"], .hibernateSpace(name: "Work", force: true)),
        (["quit", "--kill-sessions", "--force"], .quit(killSessions: true, simulateRestart: false, force: true)),
    ]
    for (arguments, expected) in cases {
        let (_, recorder) = runIsolated(arguments)
        #expect(recorder.requests == [expected], "\(arguments)")
    }
}

@Test func withoutForceTheRequestAsksToBeRefusedWhenBusy() {
    let cases: [([String], ControlRequest)] = [
        (["scratch-clear"], .scratchClear(force: false)),
        (["close", "--pane", "ab12", "--tab"], .close(target: .pane("ab12"), wholeTab: true, force: false)),
        (["remove-project", "Foo"], .removeProject(name: "Foo", fetch: false, discard: false, force: false)),
        (["hibernate", "Foo"], .hibernateProject(name: "Foo", force: false)),
        (["quit"], .quit(killSessions: false, simulateRestart: false, force: false)),
    ]
    for (arguments, expected) in cases {
        let (_, recorder) = runIsolated(arguments)
        #expect(recorder.requests == [expected], "\(arguments)")
    }
}

@Test func verbsThatTookNoArgumentsNowRejectUnknownOnes() {
    // `scratch-clear --bogus` used to clear everything; a typo must not act.
    for arguments in [["scratch-clear", "--bogus"], ["quit", "--kil-sessions"], ["wake", "Foo", "--force"]] {
        let (exit, recorder) = runIsolated(arguments)
        #expect(recorder.requests.isEmpty, "\(arguments) sent \(recorder.requests)")
        #expect(exit != 0)
    }
}

// MARK: - The wire

@Test func forceSurvivesTheWireAndOldClientsMeanNotForced() throws {
    for request: ControlRequest in [.scratchClear(force: true),
                                    .close(target: .pane("ab12"), wholeTab: true, force: true),
                                    .removeProject(name: "a", fetch: false, discard: false, force: true),
                                    .hibernateProject(name: "a", force: true),
                                    .hibernateSpace(name: "S", force: true),
                                    .quit(killSessions: true, simulateRestart: false, force: true)] {
        #expect(try ControlWire.decodeRequest(ControlWire.encodeLine(request)) == request)
    }
    #expect(try ControlWire.decodeRequest(#"{"command":"scratch-clear"}"#) == .scratchClear(force: false))
    #expect(try ControlWire.decodeRequest(#"{"command":"hibernate","project":"a"}"#)
        == .hibernateProject(name: "a", force: false))
}

// MARK: - --no-handoff

// Hibernating writes a handoff per agent pane; a script that only wants the
// memory back can say so.
@Test func noHandoffReachesTheHibernateRequests() {
    let cases: [([String], ControlRequest)] = [
        (["hibernate", "Foo", "--no-handoff"], .hibernateProject(name: "Foo", force: false, handoff: false)),
        (["hibernate", "--space", "Work", "--force", "--no-handoff"],
         .hibernateSpace(name: "Work", force: true, handoff: false)),
        (["hibernate", "Foo"], .hibernateProject(name: "Foo", force: false, handoff: true)),
    ]
    for (arguments, expected) in cases {
        let (_, recorder) = runIsolated(arguments)
        #expect(recorder.requests == [expected], "\(arguments)")
    }
}

@Test func wakeDoesNotTakeNoHandoff() {
    let (exit, recorder) = runIsolated(["wake", "Foo", "--no-handoff"])
    #expect(exit != 0)
    #expect(recorder.requests.isEmpty)
}

// MARK: - wake --fresh / --shell

// A pane that left a handoff resumes it by default. The CLI can ask for
// new conversations, or for no agents at all, for every pane alike.
@Test func wakeCarriesHowTheHandoffsComeBack() {
    let cases: [([String], ControlRequest)] = [
        (["wake", "Foo"], .wakeProject(name: "Foo", handoffs: .resume)),
        (["wake", "Foo", "--fresh"], .wakeProject(name: "Foo", handoffs: .fresh)),
        (["wake", "--shell", "Foo"], .wakeProject(name: "Foo", handoffs: .shell)),
        (["wake", "--space", "Work", "--fresh"], .wakeSpace(name: "Work", handoffs: .fresh)),
    ]
    for (arguments, expected) in cases {
        let (_, recorder) = runIsolated(arguments)
        #expect(recorder.requests == [expected], "\(arguments)")
    }
}

@Test func theTwoWakeFlagsExcludeEachOtherAndBelongToWakeOnly() {
    for arguments in [["wake", "Foo", "--fresh", "--shell"], ["wake", "Foo", "--shell", "--fresh"],
                      ["hibernate", "Foo", "--fresh"], ["hibernate", "Foo", "--shell"]] {
        let (exit, recorder) = runIsolated(arguments)
        #expect(exit != 0, "\(arguments)")
        #expect(recorder.requests.isEmpty, "\(arguments)")
    }
}


// MARK: - A reading taken for the request

/// The app's cached map freezes while Zetty is in the background: a `sleep`
/// started then read as a bare shell, and an unforced `hibernate` killed it.
/// A gated request is answered from its own reading instead.
@Test func aFreshReadingOutranksTheFrozenCache() {
    let reading = BusyPaneGate.Reading.taken(["zetty-ab12cd34": "sleep", "zetty-ee11ff22": ""])
    #expect(BusyPaneGate.command(session: "zetty-ab12cd34", reading: reading, cached: "") == "sleep")
    // An agent that has since exited is no longer busy either.
    #expect(BusyPaneGate.command(session: "zetty-ee11ff22", reading: reading, cached: "claude") == "")
}

@Test func theReadingSaysWhichPanesStillRunWorkOfTheirOwn() {
    let reading = BusyPaneGate.Reading.taken(["zetty-ab12cd34": "claude", "zetty-ee11ff22": "claude"],
                                             detached: ["zetty-ab12cd34"])
    #expect(BusyPaneGate.hasDetachedWork(session: "zetty-ab12cd34", reading: reading) == true)
    #expect(BusyPaneGate.hasDetachedWork(session: "zetty-ee11ff22", reading: reading) == false)
    // Not covered is unknown, never "nothing running".
    #expect(BusyPaneGate.hasDetachedWork(session: "zetty-00000000", reading: reading) == nil)
    #expect(BusyPaneGate.hasDetachedWork(session: "zetty-ab12cd34", reading: .failed) == nil)
    #expect(BusyPaneGate.hasDetachedWork(session: "zetty-ab12cd34", reading: nil) == nil)
}

@Test func aPaneTheReadingCannotSeeFallsBackToTheCache() {
    let reading = BusyPaneGate.Reading.taken([:])
    #expect(BusyPaneGate.command(session: "zetty-ab12cd34", reading: reading, cached: "node") == "node")
    #expect(BusyPaneGate.command(session: "zetty-ab12cd34", reading: nil, cached: "node") == "node")
    #expect(BusyPaneGate.command(session: "zetty-ab12cd34", reading: .failed, cached: nil) == nil)
}

@Test func onlyUnforcedRequestsThatEndSessionsTakeAReading() {
    let gated: [ControlRequest] = [
        .close(target: .pane("ab12"), wholeTab: false),
        .removeProject(name: "Foo", fetch: false, discard: false),
        .hibernateProject(name: "Foo"),
        .hibernateSpace(name: "Work"),
        .scratchClear(),
        .quit(killSessions: true, simulateRestart: false),
    ]
    for request in gated { #expect(request.refusesBusyPanes, "\(request)") }

    let ungated: [ControlRequest] = [
        .close(target: .pane("ab12"), wholeTab: false, force: true),
        .hibernateProject(name: "Foo", force: true),
        .scratchClear(force: true),
        .restartAgent(target: .pane("ab12")),
        .status,
        .focus(target: .pane("ab12")),
    ]
    for request in ungated { #expect(!request.refusesBusyPanes, "\(request)") }
}

// MARK: - --self

// The Claude mod's /z-hibernate names its own pane: Zetty cannot type
// /compact into a Claude running the command that asked.
@Test func selfNamesTheAskingPaneOfAProjectHibernate() {
    let (_, recorder) = runIsolated(["hibernate", "my app", "--self", "0a1b2c3d", "--no-handoff"])
    #expect(recorder.requests == [.hibernateProject(name: "my app", force: false, handoff: false, asker: "0a1b2c3d")])
    for arguments in [["hibernate", "app", "--self"], ["hibernate", "app", "--self", "--force"],
                      ["hibernate", "--space", "Work", "--self", "0a1b2c3d"], ["wake", "app", "--self", "0a1b2c3d"]] {
        let (exit, recorder) = runIsolated(arguments)
        #expect(recorder.requests.isEmpty, "\(arguments) sent \(recorder.requests)")
        #expect(exit != 0)
    }
}

@Test func theAskingPaneSurvivesTheWireAndOldClientsNameNone() throws {
    let request = ControlRequest.hibernateProject(name: "a", force: false, handoff: true, asker: "0a1b2c3d")
    #expect(try ControlWire.decodeRequest(ControlWire.encodeLine(request)) == request)
    #expect(try ControlWire.decodeRequest(#"{"command":"hibernate","project":"a"}"#)
        == .hibernateProject(name: "a", asker: nil))
}

// MARK: - quit --simulate-power-loss

@Test func simulatePowerLossReachesTheRequest() {
    let (_, recorder) = runIsolated(["quit", "--simulate-power-loss"])
    #expect(recorder.requests == [.quit(killSessions: false, simulateRestart: false, force: false,
                                        simulatePowerLoss: true)])
}

@Test func simulatePowerLossRoundTripsAndDefaultsOff() throws {
    let request = ControlRequest.quit(killSessions: false, simulateRestart: false, force: true, simulatePowerLoss: true)
    let data = try JSONEncoder().encode(request)
    #expect(try JSONDecoder().decode(ControlRequest.self, from: data) == request)
    let old = Data(#"{"command":"quit","killSessions":false,"simulateRestart":false}"#.utf8)
    #expect(try JSONDecoder().decode(ControlRequest.self, from: old)
        == .quit(killSessions: false, simulateRestart: false, force: false, simulatePowerLoss: false))
}

@Test func simulatePowerLossAndSimulateRestartAreExclusive() {
    let (exit, recorder) = runIsolated(["quit", "--simulate-power-loss", "--simulate-restart"])
    #expect(exit == 2)
    #expect(recorder.requests.isEmpty)
}

@Test func simulatePowerLossIsGatedOnBusyPanes() {
    #expect(ControlRequest.quit(killSessions: false, simulateRestart: false, simulatePowerLoss: true).refusesBusyPanes)
}

// MARK: - One request's reading, put together from its two halves

@Test func aHalfThatCannotBeReadFailsTheWholeReading() {
    // Server panes with no server to ask, or a ps that timed out: busy
    // cannot be known, so nothing unforced goes ahead.
    #expect(BusyPaneGate.reading(zmx: .read(["zetty-aaaaaaaa": ""]), server: .unreadable) == .failed)
    #expect(BusyPaneGate.reading(zmx: .unreadable, server: .read([:])) == .failed)
}

@Test func twoReadHalvesMergeIntoOneReading() {
    let reading = BusyPaneGate.reading(zmx: .read(["zetty-aaaaaaaa": "sleep"]),
                                       server: .read(["zetty-bbbbbbbb": ""]),
                                       detached: ["zetty-aaaaaaaa"])
    #expect(reading == .taken(["zetty-aaaaaaaa": "sleep", "zetty-bbbbbbbb": ""], detached: ["zetty-aaaaaaaa"]))
}

@Test func nothingToReadIsNoReading() {
    #expect(BusyPaneGate.reading(zmx: .nothing, server: .nothing) == nil)
    #expect(BusyPaneGate.reading(zmx: .nothing, server: .read([:])) == .taken([:]))
}

// A hibernate somebody asked for ends an idle Claude without asking: its
// conversation is handed off, so it is not "busy" (Glen, 2026-10-18).
@Test func aRequestedHibernateEndsAnIdleClaudeWithoutAsking() {
    #expect(BusyPaneGate.handsOffQuietly(foreground: "claude", agentStatus: .idle, hasBackgroundWork: false))
    // Claude's notification after a minute at its prompt.
    #expect(BusyPaneGate.handsOffQuietly(foreground: "claude", agentStatus: .needsAttention, hasBackgroundWork: false))
}

@Test func aRequestedHibernateStillAsksAboutAnythingElse() {
    func quiet(_ foreground: String?, _ status: AgentStatus?, work: Bool = false) -> Bool {
        BusyPaneGate.handsOffQuietly(foreground: foreground, agentStatus: status, hasBackgroundWork: work)
    }
    #expect(!quiet("claude", .running))
    // No hook has spoken: at rest is not proven.
    #expect(!quiet("claude", nil))
    #expect(!quiet("claude", .idle, work: true))
    // Codex's one hook is turn ended, so idle is all it ever says.
    #expect(!quiet("codex", .idle))
    #expect(!quiet("sleep", .idle))
    #expect(!quiet(nil, .idle))
}
