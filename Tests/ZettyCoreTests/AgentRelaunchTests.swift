import Foundation
import Testing
@testable import ZettyCore

// MARK: - The way out, per harness

// Measured 2026-12-10 in the isolated test app. Claude on SIGTERM shuts down
// exactly as on `/exit` (it prints "Resume this session with: claude --resume
// …"), whatever its box holds. Codex on SIGTERM or SIGINT dies on the spot
// and leaves the terminal on its alternate screen with mouse tracking and
// the kitty keyboard flags still on, so it has to be typed out of.
@Test func claudeIsSignalledOutAndCodexIsTypedOut() {
    #expect(AgentResume.quit(for: .claude) == .terminate)
    #expect(AgentResume.quit(for: .codex) == .typed("/quit"))
}

@Test func aHarnessWithNoKnownWayOutRefusesRatherThanGuessing() {
    for kind in [AgentKind.opencode, .aider, .gemini, .hermes] {
        #expect(AgentResume.quit(for: kind) == nil)
        #expect(AgentResume.canRestart(kind) == false)
    }
}

// MARK: - Clearing Codex's composer before /quit

private func fixture(_ name: String) throws -> String {
    let url = try #require(Bundle.module.url(forResource: name, withExtension: "vt",
                                             subdirectory: "Fixtures/promptbox"))
    return String(decoding: try Data(contentsOf: url), as: UTF8.self)
}

@Test func anEmptyCodexComposerIsReadyForTheQuitLine() throws {
    var clearer = CodexBoxClearer()
    #expect(clearer.next(vtScreen: try fixture("codex-empty")) == .typeQuit)
}

// Typed after a draft, `/quit` was submitted WITH it as a prompt (the restart
// then waited out its budget with Codex still running).
@Test func aCodexDraftIsClearedLineByLine() throws {
    var clearer = CodexBoxClearer()
    #expect(clearer.next(vtScreen: try fixture("codex-draft")) == .clearLine)
}

@Test func aWorkingCodexIsInterruptedBeforeItsComposerIsTouched() throws {
    var clearer = CodexBoxClearer()
    #expect(clearer.next(vtScreen: try fixture("codex-working")) == .interrupt)
}

// A menu row (`› 1. Yes, proceed`) is not text Ctrl+U can remove: once a
// clear left the composer as it was, Escape dismisses the question.
@Test func aCodexQuestionThatSurvivesAClearIsDismissed() throws {
    var clearer = CodexBoxClearer()
    let question = try fixture("codex-question")
    #expect(clearer.next(vtScreen: question) == .clearLine)
    #expect(clearer.next(vtScreen: question) == .dismiss)
    // And a clear is tried again after that, rather than Escape forever.
    #expect(clearer.next(vtScreen: question) == .clearLine)
}

@Test func aDraftThatShrinksKeepsBeingCleared() throws {
    var clearer = CodexBoxClearer()
    let bold = "\u{1B}[1m", reset = "\u{1B}[0m"
    #expect(clearer.next(vtScreen: "\(bold)› \(reset)first\n  second\n  third") == .clearLine)
    #expect(clearer.next(vtScreen: "\(bold)› \(reset)first\n  second") == .clearLine)
    #expect(clearer.next(vtScreen: "\(bold)› \(reset)first") == .clearLine)
}

@Test func noComposerOnScreenIsDismissed() {
    var clearer = CodexBoxClearer()
    #expect(clearer.next(vtScreen: "some full-screen dialog\n  Press enter to continue") == .dismiss)
}

// MARK: - The relaunch, tick by tick

private let t0 = Date(timeIntervalSince1970: 1_000_000)
private func at(_ seconds: TimeInterval) -> Date { t0 + seconds }
private let claudeUp = PaneForeground.tool(name: "claude", pid: 4242)
private let codexUp = PaneForeground.tool(name: "codex", pid: 5151)

private func claudeRestart() -> AgentRelaunch {
    AgentRelaunch(agent: .claude, returning: .claude, quit: .terminate, start: t0)
}

@Test func claudeIsSignalledOnceThenResumedOnceTheShellIsBack() {
    var relaunch = claudeRestart()
    #expect(relaunch.step(claudeUp, now: at(0)) { false } == .terminate(pid: 4242))
    #expect(relaunch.step(claudeUp, now: at(0.5)) { false } == .wait)
    #expect(relaunch.step(.shell, now: at(1.5)) { false } == .sendLine)
    // The line goes once, however many ticks follow.
    #expect(relaunch.step(.shell, now: at(2)) { false } == .wait)
}

// A `ps` that failed, or a session pid that no longer names the shell, is
// not evidence the agent has gone: the line typed then would land in the
// running agent as a chat message.
@Test func anUnreadableForegroundNeverSendsTheLine() {
    var relaunch = claudeRestart()
    _ = relaunch.step(claudeUp, now: at(0)) { false }
    for tick in 1...20 {
        #expect(relaunch.step(.unknown, now: at(Double(tick) * 0.5)) { false } == .wait)
    }
}

@Test func anAgentThatNeverQuitsTimesOutWithoutSendingTheLine() {
    var relaunch = claudeRestart()
    _ = relaunch.step(claudeUp, now: at(0)) { false }
    #expect(relaunch.step(claudeUp, now: at(29)) { false } == .wait)
    #expect(relaunch.step(claudeUp, now: at(30)) { false } == .finish(.didNotQuit))
    #expect(relaunch.step(.shell, now: at(31)) { false } == .wait)
}

// The two phases had one deadline: a quit that took most of it left the
// resume a few seconds, and a pane still loading was reported as not back.
@Test func comingBackGetsItsOwnBudget() {
    var relaunch = claudeRestart()
    _ = relaunch.step(claudeUp, now: at(0)) { false }
    #expect(relaunch.step(.shell, now: at(25)) { false } == .sendLine)
    #expect(relaunch.step(.shell, now: at(60)) { false } == .wait)
    #expect(relaunch.step(.shell, now: at(85)) { false } == .finish(.didNotComeBack))
}

@Test func theAgentMustStayUpAndDrawItsInputBeforeTheCoverLifts() {
    var relaunch = claudeRestart()
    _ = relaunch.step(claudeUp, now: at(0)) { false }
    _ = relaunch.step(.shell, now: at(1)) { false }
    var drawn = false
    for tick in 1...4 {
        #expect(relaunch.step(claudeUp, now: at(1 + Double(tick) * 0.5)) { drawn } == .wait)
    }
    // Five sightings, but its input is not drawn yet.
    #expect(relaunch.step(claudeUp, now: at(3.5)) { drawn } == .wait)
    drawn = true
    #expect(relaunch.step(claudeUp, now: at(4)) { drawn } == .finish(.back))
}

@Test func anAgentThatFlickersStartsCountingOver() {
    var relaunch = claudeRestart()
    _ = relaunch.step(claudeUp, now: at(0)) { false }
    _ = relaunch.step(.shell, now: at(1)) { false }
    for tick in 1...4 { _ = relaunch.step(claudeUp, now: at(1 + Double(tick) * 0.5)) { true } }
    #expect(relaunch.step(.shell, now: at(3.5)) { true } == .wait)
    #expect(relaunch.step(claudeUp, now: at(4)) { true } == .wait)
}

@Test func anAgentSeenButNeverDrawnIsUncoveredAtTheDeadline() {
    var relaunch = claudeRestart()
    _ = relaunch.step(claudeUp, now: at(0)) { false }
    _ = relaunch.step(.shell, now: at(1)) { false }
    for tick in 1...10 { _ = relaunch.step(claudeUp, now: at(1 + Double(tick))) { false } }
    #expect(relaunch.step(claudeUp, now: at(61)) { false } == .finish(.back))
}

@Test func codexIsTypedOutAndItsEnterRetriedOnce() {
    var relaunch = AgentRelaunch(agent: .codex, returning: .codex, quit: .typed("/quit"), start: t0)
    #expect(relaunch.step(codexUp, now: at(0)) { false } == .typeQuit)
    #expect(relaunch.step(codexUp, now: at(2)) { false } == .wait)
    #expect(relaunch.step(codexUp, now: at(3)) { false } == .retryQuitEnter)
    #expect(relaunch.step(codexUp, now: at(4)) { false } == .wait)
    #expect(relaunch.step(.shell, now: at(5)) { false } == .sendLine)
}

// A handoff can bring back a different harness: the old one must go, and
// the new one is the one waited for.
@Test func aHandoffWaitsForTheNewHarness() {
    var relaunch = AgentRelaunch(agent: .claude, returning: .codex, quit: .terminate, start: t0)
    _ = relaunch.step(claudeUp, now: at(0)) { true }
    _ = relaunch.step(.shell, now: at(1)) { true }
    for tick in 1...6 {
        #expect(relaunch.step(claudeUp, now: at(1 + Double(tick) * 0.5)) { true } == .wait)
    }
    for tick in 1...4 { _ = relaunch.step(codexUp, now: at(5 + Double(tick) * 0.5)) { true } }
    #expect(relaunch.step(codexUp, now: at(8)) { true } == .finish(.back))
}

@Test func anAgentAlreadyGoneIsResumedStraightAway() {
    var relaunch = claudeRestart()
    #expect(relaunch.step(.shell, now: at(0)) { false } == .sendLine)
}

// MARK: - Who is in front of the pane

private let psRows = """
5000 1 5000 Ss ttys040 0:01.00 1024 -zsh
5001 5000 5001 S+ ttys040 0:01.00 1024 claude --resume abc
6000 1 6000 Ss+ ttys041 0:01.00 1024 -zsh
7000 1 7000 Ss ttys042 0:01.00 1024 -zsh
7001 7000 7001 Z+ ttys042 0:00.00 0 (claude)
8000 1 8000 Ss ttys043 0:01.00 1024 -zsh
"""

@Test func theForegroundNamesTheAgentAndItsPid() {
    #expect(ForegroundProcess.foreground(forSessionPID: 5000, psOutput: psRows)
            == .tool(name: "claude", pid: 5001))
}

@Test func aShellInFrontIsSaidSo() {
    #expect(ForegroundProcess.foreground(forSessionPID: 6000, psOutput: psRows) == .shell)
}

@Test func whatCannotBeReadIsUnknownNotTheShell() {
    // No such session, no terminal, nothing in front, an agent exited but not
    // yet reaped: none of these say the shell has the terminal back.
    #expect(ForegroundProcess.foreground(forSessionPID: 9999, psOutput: psRows) == .unknown)
    #expect(ForegroundProcess.foreground(forSessionPID: 8000, psOutput: psRows) == .unknown)
    #expect(ForegroundProcess.foreground(forSessionPID: 7000, psOutput: psRows) == .unknown)
    #expect(ForegroundProcess.foreground(forSessionPID: 5000, psOutput: "") == .unknown)
}
