import Foundation
import Testing
@testable import ZettyCore

/// Which panes move onto the bundled zmx, and when (spec
/// 2026-12-09-zmx-auto-migration-design.md, section 2).

private typealias Policy = ZmxMigrationPolicy

/// An idle shell on 0.6.0 while 1.0.2 is bundled, not focused, awake: the
/// pane every rule below changes one fact of.
private func pane(_ change: (inout Policy.Pane) -> Void = { _ in }) -> Policy.Pane {
    var pane = Policy.Pane(sessionVersion: "0.6.0", bundledVersion: "1.0.2", foreground: "")
    change(&pane)
    return pane
}

@Test func anIdleShellOnAnOldVersionMoves() {
    #expect(Policy.decide(pane(), mode: .automatic) == .move(resume: false))
    #expect(Policy.decide(pane(), mode: .manual) == .move(resume: false))
}

@Test func aPaneOnTheBundledVersionStays() {
    #expect(Policy.decide(pane { $0.sessionVersion = "1.0.2" }, mode: .automatic) == .current)
    // Unknown to the map: new since launch, so on the bundled copy.
    #expect(Policy.decide(pane { $0.sessionVersion = nil }, mode: .forced) == .current)
    // No bundled zmx at all: nowhere to move to.
    #expect(Policy.decide(pane { $0.bundledVersion = nil }, mode: .forced) == .current)
}

@Test func aBusyPaneWaits() {
    #expect(Policy.decide(pane { $0.foreground = "sleep" }, mode: .automatic) == .wait(.busy("sleep")))
    #expect(Policy.decide(pane { $0.foreground = "nvim" }, mode: .manual) == .wait(.busy("nvim")))
}

@Test func forceMovesABusyPane() {
    #expect(Policy.decide(pane { $0.foreground = "sleep" }, mode: .forced) == .move(resume: false))
}

@Test func anUnprobedPaneWaitsEvenWhenForced() {
    // Nothing read: it could be an agent whose conversation would be lost.
    for mode in [Policy.Mode.automatic, .manual, .forced] {
        #expect(Policy.decide(pane { $0.foreground = nil }, mode: mode) == .wait(.unprobed))
    }
}

@Test func anIdleClaudeMovesWithItsConversation() {
    let idle = pane {
        $0.foreground = "claude"; $0.agentStatus = .idle; $0.resumable = true; $0.promptBoxEmpty = true
    }
    #expect(Policy.decide(idle, mode: .automatic) == .move(resume: true))
    // needsAttention at rest counts when the box is empty, as it does for
    // hibernation: Claude reports it after a minute at its prompt too.
    let waiting = pane {
        $0.foreground = "claude"; $0.agentStatus = .needsAttention; $0.resumable = true; $0.promptBoxEmpty = true
    }
    #expect(Policy.decide(waiting, mode: .automatic) == .move(resume: true))
}

@Test func aClaudeWithADraftOrAQuestionWaits() {
    // A permission question replaces the box with a menu, so the box does
    // not read empty: moving would end the turn and lose the question.
    for status in [AgentStatus.idle, .needsAttention] {
        let asking = pane {
            $0.foreground = "claude"; $0.agentStatus = status; $0.resumable = true; $0.promptBoxEmpty = false
        }
        #expect(Policy.decide(asking, mode: .automatic) == .wait(.draft))
        #expect(Policy.decide(asking, mode: .manual) == .wait(.draft))
        #expect(Policy.decide(asking, mode: .forced) == .move(resume: true))
        // A screen that could not be read is not an empty box.
        let unread = pane { $0.foreground = "claude"; $0.agentStatus = status; $0.resumable = true }
        #expect(Policy.decide(unread, mode: .automatic) == .wait(.unprobed))
    }
}

@Test func aShellWithJobsWaits() {
    // `npm run dev &` or an editor stopped with ^Z: ending the session
    // hangs them up.
    let jobs = pane { $0.shellHasJobs = true }
    #expect(Policy.decide(jobs, mode: .automatic) == .wait(.jobs))
    #expect(Policy.decide(jobs, mode: .manual) == .wait(.jobs))
    #expect(Policy.decide(jobs, mode: .forced) == .move(resume: false))
}

@Test func aWorkingClaudeWaits() {
    let working = pane { $0.foreground = "claude"; $0.agentStatus = .running; $0.resumable = true }
    #expect(Policy.decide(working, mode: .automatic) == .wait(.busy("claude")))
    // No hook status is not idle (the isolated test app gets none).
    let unknown = pane { $0.foreground = "claude"; $0.resumable = true }
    #expect(Policy.decide(unknown, mode: .manual) == .wait(.busy("claude")))
    // Its own dev server still running.
    let serving = pane {
        $0.foreground = "claude"; $0.agentStatus = .idle; $0.resumable = true; $0.hasBackgroundWork = true
    }
    #expect(Policy.decide(serving, mode: .automatic) == .wait(.busy("claude")))
}

@Test func codexAlwaysWaitsUnlessForced() {
    // Its one hook is turn ended, so idle is all it ever reports.
    let codex = pane { $0.foreground = "codex"; $0.agentStatus = .idle; $0.resumable = true }
    #expect(Policy.decide(codex, mode: .automatic) == .wait(.busy("codex")))
    #expect(Policy.decide(codex, mode: .forced) == .move(resume: true))
}

@Test func anAgentWithNoConversationNeverMoves() {
    let idle = pane { $0.foreground = "claude"; $0.agentStatus = .idle; $0.resumable = false }
    #expect(Policy.decide(idle, mode: .automatic) == .wait(.noConversation))
    let forced = pane { $0.foreground = "aider"; $0.resumable = false }
    #expect(Policy.decide(forced, mode: .forced) == .wait(.noConversation))
}

@Test func theFocusedPaneWaitsWhileItIsTypedIn() {
    let typing = pane { $0.isFocused = true; $0.sinceKeyInput = 5 }
    #expect(Policy.decide(typing, mode: .automatic) == .wait(.typing))
    // Quiet long enough, or never typed in, or not focused.
    #expect(Policy.decide(pane { $0.isFocused = true; $0.sinceKeyInput = 31 }, mode: .automatic)
        == .move(resume: false))
    #expect(Policy.decide(pane { $0.isFocused = true }, mode: .automatic) == .move(resume: false))
    #expect(Policy.decide(pane { $0.sinceKeyInput = 1 }, mode: .automatic) == .move(resume: false))
    // Somebody asked: the typing rule is the automatic pass's alone.
    #expect(Policy.decide(typing, mode: .manual) == .move(resume: false))
}

@Test func aPaneWatchedFromAnotherMacWaits() {
    let watched = pane { $0.remoteViewer = true }
    #expect(Policy.decide(watched, mode: .automatic) == .wait(.remoteViewer))
    #expect(Policy.decide(watched, mode: .manual) == .wait(.remoteViewer))
    #expect(Policy.decide(watched, mode: .forced) == .wait(.remoteViewer))
}

@Test func panesThatCannotMoveWaitInEveryMode() {
    for mode in [Policy.Mode.automatic, .manual, .forced] {
        #expect(Policy.decide(pane { $0.unreachable = true }, mode: mode) == .wait(.unreachable))
        #expect(Policy.decide(pane { $0.scratch = true }, mode: mode) == .wait(.scratch))
        #expect(Policy.decide(pane { $0.projectHibernated = true }, mode: mode) == .wait(.hibernated))
        #expect(Policy.decide(pane { $0.jobInFlight = true }, mode: mode) == .wait(.inFlight))
    }
}

@Test func aFailedPaneBacksOffOnlyForTheAutomaticPass() {
    let failed = pane { $0.backingOff = true }
    #expect(Policy.decide(failed, mode: .automatic) == .wait(.backingOff))
    #expect(Policy.decide(failed, mode: .manual) == .move(resume: false))
}

@Test func everyReasonSaysWhyInWords() {
    let reasons: [Policy.Reason] = [.unreachable, .scratch, .hibernated, .remoteViewer, .typing,
                                    .busy("sleep"), .unprobed, .noConversation, .inFlight, .backingOff,
                                    .draft, .jobs]
    for reason in reasons { #expect(!reason.description.isEmpty) }
    #expect(Policy.Reason.busy("sleep").description.contains("sleep"))
}

// MARK: - The server target (`zetty migrate`)

@Test func serverTargetMovesAPaneAlreadyOnTheBundledZmx() {
    let onBundled = pane { $0.sessionVersion = "1.0.2" }
    #expect(Policy.decide(onBundled, mode: .manual) == .current)
    #expect(Policy.decide(onBundled, mode: .manual, target: .server) == .move(resume: false))
}

@Test func serverTargetMovesAPaneWhoseVersionIsUnknown() {
    #expect(Policy.decide(pane { $0.sessionVersion = nil }, mode: .manual, target: .server) == .move(resume: false))
    #expect(Policy.decide(pane { $0.bundledVersion = nil }, mode: .manual, target: .server) == .move(resume: false))
}

@Test func serverTargetKeepsTheIdleRules() {
    let busy = pane { $0.foreground = "npm" }
    #expect(Policy.decide(busy, mode: .manual, target: .server) == .wait(.busy("npm")))
    #expect(Policy.decide(busy, mode: .forced, target: .server) == .move(resume: false))
    let draft = pane {
        $0.foreground = "claude"; $0.agentStatus = .idle; $0.promptBoxEmpty = false; $0.resumable = true
    }
    #expect(Policy.decide(draft, mode: .manual, target: .server) == .wait(.draft))
    let working = pane {
        $0.foreground = "claude"; $0.agentStatus = .running; $0.promptBoxEmpty = true; $0.resumable = true
    }
    #expect(Policy.decide(working, mode: .manual, target: .server) == .wait(.busy("claude")))
    #expect(Policy.decide(pane { $0.remoteViewer = true }, mode: .forced, target: .server) == .wait(.remoteViewer))
}

/// A whole-Mac migrate runs while you keep working: a pane being typed in
/// waits, even with --force (which overrides "busy" only).
@Test func serverTargetWaitsWhileAPaneIsTypedIn() {
    let typed = pane { $0.isFocused = true; $0.sinceKeyInput = 5 }
    #expect(Policy.decide(typed, mode: .manual, target: .server) == .wait(.typing))
    #expect(Policy.decide(typed, mode: .forced, target: .server) == .wait(.typing))
    let quiet = pane { $0.isFocused = true; $0.sinceKeyInput = 60 }
    #expect(Policy.decide(quiet, mode: .manual, target: .server) == .move(resume: false))
    // `zetty zmx migrate` keeps its old behavior.
    #expect(Policy.decide(typed, mode: .manual) == .move(resume: false))
}
