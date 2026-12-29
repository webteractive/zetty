import Foundation
import Testing
@testable import ZettyCore

/// `zetty move`'s steps on the source (spec 2026-12-28-move-work-between-macs-design.md).

private let home = "/Users/me"

private func agent(_ pane: String, tab: Int = 0, leaf: Int = 0, busy: Bool = false) -> MoveFlow.AgentPane {
    MoveFlow.AgentPane(pane: pane, tab: tab, leaf: leaf, harness: .claude, account: nil, busy: busy)
}

private func facts(agents: [MoveFlow.AgentPane] = [agent("p1")], hibernated: Bool = false, isHome: Bool = false,
                   asker: String? = nil) -> MoveFlow.Facts {
    MoveFlow.Facts(name: "api", from: "laptop", rootPath: "/Users/me/api", isHome: isHome, isScratch: false,
                   isClone: false, hibernated: hibernated, agents: agents, asker: asker, home: home)
}

private let plan = MoveFlow.PlanAnswer.plan(mode: "git", bytes: 100, files: 3, notMoved: [])

private func brief(_ pane: String) -> PaneBrief {
    PaneBrief(pane: pane, tab: 0, leaf: 0, harness: .claude, account: nil, path: "\(home)/.zetty/transfers/\(pane).md")
}

private func flow(_ ask: MoveFlow.Ask = MoveFlow.Ask(project: "api", to: "mini")) -> MoveFlow {
    var f = MoveFlow(ask: ask)
    #expect(f.next(after: .started) == .check)
    return f
}

private func outcome(_ step: MoveFlow.Step) -> MoveOutcome? {
    if case .answer(let o) = step { return o }
    return nil
}

@Test func refusalChangesNothing() {
    var f = flow()
    let step = f.next(after: .checked(facts(isHome: true), plan, .ready))
    #expect(outcome(step)?.outcome == "refused")
    #expect(outcome(step)?.reason == "Home can't be moved")
    #expect(f.next(after: .answered) == .finished)

    // The target's refusal, and the plan's, are refusals too.
    var g = flow()
    #expect(outcome(g.next(after: .checked(facts(), plan, .refused("mini has no room"))))?.reason == "mini has no room")
    var h = flow()
    #expect(outcome(h.next(after: .checked(facts(), .refused("it has submodules"), .ready)))?.outcome == "refused")
}

@Test func aDryRunPlansAndStops() {
    var f = flow(MoveFlow.Ask(project: "api", to: "mini", dryRun: true))
    let step = f.next(after: .checked(facts(hibernated: true), plan, .ready))
    #expect(outcome(step)?.outcome == "planned")
    #expect(outcome(step)?.sent == MoveOutcome.Sent(mode: "git", bytes: 100, files: 3))
    #expect(outcome(step)?.reason?.contains("hibernated") == true)
    #expect(f.next(after: .answered) == .finished)
}

@Test func failureAfterBriefsResumesLocally() {
    var f = flow()
    #expect(f.next(after: .checked(facts(), plan, .ready)) == .briefs([agent("p1")]))
    #expect(f.next(after: .briefsWritten([brief("p1")])) == .mark(.uncertain))
    #expect(f.next(after: .marked) == .send)
    #expect(f.next(after: .sendFailed("mini refused: a folder is in the way")) == .resumeHere([brief("p1")]))
    #expect(f.next(after: .resumedHere(failures: [])) == .clearMark)
    let step = f.next(after: .cleared)
    #expect(outcome(step)?.outcome == "failed")
    #expect(outcome(step)?.reason?.contains("a folder is in the way") == true)
    // The project stays awake and unmarked.
    #expect(f.next(after: .answered) == .finished)
}

@Test func aRestartThatFailsMarksTheProjectFailed() {
    var f = flow()
    _ = f.next(after: .checked(facts(), plan, .ready))
    _ = f.next(after: .briefsWritten([brief("p1")]))
    _ = f.next(after: .marked)
    _ = f.next(after: .sendFailed("no room"))
    #expect(f.next(after: .resumedHere(failures: ["tab 1 pane 1: no claude"])) == .mark(.failed))
    let step = f.next(after: .marked)
    #expect(outcome(step)?.outcome == "failed")
    #expect(outcome(step)?.next == "zetty move --resume api")
}

@Test func uncertainMoveParksWithResume() {
    var f = flow()
    _ = f.next(after: .checked(facts(), plan, .ready))
    _ = f.next(after: .briefsWritten([brief("p1")]))
    #expect(f.next(after: .sent(path: "/Users/you/api", MoveOutcome.Sent(mode: "git", bytes: 1, files: 1)))
        == .moveIn(path: "/Users/you/api"))
    let step = f.next(after: .moveInUnanswered("the link dropped"))
    #expect(outcome(step)?.outcome == "uncertain")
    #expect(outcome(step)?.next?.contains("zetty move --resume api") == true)
    #expect(f.next(after: .answered) == .park(.uncertain))
    #expect(f.next(after: .parked) == .finished)
    #expect(f.briefs == [brief("p1")], "kept for --resume")

    // A send that went quiet after the files went is uncertain too.
    var g = flow()
    _ = g.next(after: .checked(facts(), plan, .ready))
    _ = g.next(after: .briefsWritten([brief("p1")]))
    #expect(outcome(g.next(after: .sendDropped("quiet for 60 s")))?.outcome == "uncertain")
}

@Test func successAnswersBeforeParking() {
    var f = flow()
    _ = f.next(after: .checked(facts(), plan, .ready))
    _ = f.next(after: .briefsWritten([brief("p1")]))
    _ = f.next(after: .sent(path: "/Users/you/api", MoveOutcome.Sent(mode: "git", bytes: 1, files: 1)))
    let panes = [MoveOutcome.PaneResult(tab: 0, leaf: 0, kind: "agent", result: "resumed")]
    let step = f.next(after: .movedIn(panes))
    #expect(outcome(step)?.outcome == "moved")
    #expect(outcome(step)?.path == "/Users/you/api")
    #expect(outcome(step)?.panes == panes)
    #expect(f.next(after: .answered) == .park(.moved))
    #expect(f.next(after: .parked) == .finished)
}

@Test func askerAgentNeedsBrief() {
    var f = flow(MoveFlow.Ask(project: "api", to: "mini", asker: "p1"))
    let step = f.next(after: .checked(facts(agents: [agent("p1"), agent("p2")], asker: "p1"), plan, .ready))
    #expect(outcome(step)?.outcome == "refused")
    #expect(outcome(step)?.reason == "this pane's agent must write its own brief")
    let next = outcome(step)?.next ?? ""
    #expect(next.contains("Write a handoff brief to \(home)/.zetty/transfers/move-p1.md"))
    #expect(next.contains("zetty move api --to mini --brief \(home)/.zetty/transfers/move-p1.md"))

    // With its brief, the others are asked for theirs and it is not.
    var g = flow(MoveFlow.Ask(project: "api", to: "mini", brief: "mine", asker: "p1"))
    #expect(g.next(after: .checked(facts(agents: [agent("p1"), agent("p2")], asker: "p1"), plan, .ready))
        == .briefs([agent("p2")]))
    #expect(g.askerAgent == agent("p1"))
}

@Test func busyAgentRefusesWithoutForce() {
    var f = flow()
    let step = f.next(after: .checked(facts(agents: [agent("p1", tab: 1, leaf: 2, busy: true)]), plan, .ready))
    #expect(outcome(step)?.outcome == "refused")
    #expect(outcome(step)?.reason?.contains("tab 2 pane 3") == true)
    #expect(outcome(step)?.next == "zetty move api --to mini --force")

    var g = flow(MoveFlow.Ask(project: "api", to: "mini", force: true))
    #expect(g.next(after: .checked(facts(agents: [agent("p1", busy: true)]), plan, .ready))
        == .briefs([agent("p1", busy: true)]))
}

@Test func hibernatedProjectIsWokenFirst() {
    var f = flow()
    // Hibernated, its agents are not running: they are known once it wakes.
    #expect(f.next(after: .checked(facts(agents: [], hibernated: true), plan, .ready)) == .wake)
    #expect(f.next(after: .woke([agent("p1")])) == .briefs([agent("p1")]))
    #expect(f.facts?.agents == [agent("p1")])

    var g = flow()
    _ = g.next(after: .checked(facts(hibernated: true), plan, .ready))
    #expect(outcome(g.next(after: .wakeFailed("no server")))?.outcome == "failed")
}

@Test func aProjectWithoutAgentsGoesStraightToSending() {
    var f = flow()
    #expect(f.next(after: .checked(facts(agents: []), plan, .ready)) == .mark(.uncertain))
    #expect(f.next(after: .marked) == .send)
}

@Test func namesWithSpacesAreQuotedInNext() {
    var f = flow(MoveFlow.Ask(project: "my api", to: "mini"))
    let step = f.next(after: .checked(facts(agents: [agent("p1", busy: true)]), plan, .ready))
    #expect(outcome(step)?.next == "zetty move 'my api' --to mini --force")
}

/// zettyd's words for a link that dropped after the files went.
@Test func aSendErrorAfterTheFilesWentIsUncertain() {
    #expect(MoveFlow.sendFailure("no answer from mini after the files were sent: timed out")
        == .sendDropped("no answer from mini after the files were sent: timed out"))
    #expect(MoveFlow.sendFailure("mini refused: no room") == .sendFailed("mini refused: no room"))
}

@Test func resumeTakesAFailedOrUncertainMove() {
    let at = Date(timeIntervalSince1970: 0)
    let kept = ProjectMoveMark(state: .uncertain, machine: "mini", machineID: "n1", at: at, id: "m1",
                               briefs: [brief("p1")])
    #expect(MoveFlow.resume(project: "api", mark: kept) == .success([brief("p1")]))
    #expect(MoveFlow.resume(project: "api", mark: nil) == .failure(MoveFlow.Refusal("api was not moved")))
    let moved = ProjectMoveMark(state: .moved, machine: "mini", machineID: "n1", at: at, id: "m1")
    #expect(MoveFlow.resume(project: "api", mark: moved)
        == .failure(MoveFlow.Refusal("api moved to mini: move it back from there")))
}

/// The prompt an agent moving its own project follows, as the core words it
/// (`zetty_agent_core::lines::write_prompt`).
@Test func theWritePromptIsTheCores() {
    #expect(ProjectMove.writePrompt(briefPath: "/b.md") == "Write a handoff brief to /b.md for a fresh session "
        + "that will take over this work in this directory. It starts with nothing but that file, so make it "
        + "self-contained: the goal, what is done and what is verified, decisions made and why, the files "
        + "involved, anything uncommitted or half-done, open questions, and the exact next step. Markdown, as "
        + "long as it needs and no longer. Write the file and stop there: this session ends once it exists.")
}

/// A parked project says where it went, in `zetty status` and its JSON.
@Test func statusShowsAMovedProject() throws {
    let project = StatusSnapshot.Project(name: "api", isActive: false, hibernated: true, tabs: [],
                                         movedTo: "mini", movedAt: "2026-12-29T10:00:00Z")
    let lines = ControlCLI.statusLines(StatusSnapshot(projects: [project]))
    #expect(lines.contains("☾ api  (moved to mini)"))
    let json = try JSONEncoder().encode(project)
    let back = try JSONDecoder().decode(StatusSnapshot.Project.self, from: json)
    #expect(back.movedTo == "mini" && back.movedAt == "2026-12-29T10:00:00Z")
}

@Test func aLandedButUnrecordedMoveIsUncertain() {
    #expect(MoveFlow.sendFailure("the move landed on mini but this Mac's record was not kept: disk full")
        == .sendDropped("the move landed on mini but this Mac's record was not kept: disk full"))
}

/// `zetty move --resume` answers `resumed`, exit 0.
@Test func aResumeExitsZeroAndSaysSo() {
    #expect(MoveOutcome.exitCode("resumed") == 0)
    let o = MoveOutcome(outcome: "resumed", project: "api", from: "laptop", to: "laptop",
                        panes: [MoveOutcome.PaneResult(tab: 0, leaf: 0, kind: "claude", result: "restarted")])
    #expect(ControlCLI.moveLines(o).first == "resumed api here")
}

/// A kept brief is the agent's words about the work: only this user reads it.
@Test func aKeptBriefIsPrivate() throws {
    let home = FileManager.default.temporaryDirectory.appendingPathComponent("kept-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: home) }
    let path = try ProjectMove.keepBrief("the work", id: "m1", home: home.path)
    #expect(path == home.appendingPathComponent(".zetty/transfers/move-m1-asker.md").path)
    #expect(try String(contentsOfFile: path, encoding: .utf8) == "the work")
    let file = try FileManager.default.attributesOfItem(atPath: path)[.posixPermissions] as? Int
    let dir = try FileManager.default.attributesOfItem(
        atPath: (path as NSString).deletingLastPathComponent)[.posixPermissions] as? Int
    #expect(file == 0o600)
    #expect(dir == 0o700)
}

/// The app names panes by their UUID; the suggested brief takes the pane's
/// short id, as every other pane name the CLI shows.
@Test func theAskersBriefIsNamedByItsShortID() {
    let id = "B487CB82-1111-2222-3333-444455556666"
    var f = flow()
    let step = f.next(after: .checked(facts(agents: [agent(id)], asker: id), plan, .ready))
    #expect(outcome(step)?.next?.contains("\(home)/.zetty/transfers/move-b487cb82.md") == true)
}

// Final review 2026-12-29: an app that quits mid-move still knows, when it
// opens again, that the project may be on the other Mac.
@Test func aMoveIsMarkedUncertainBeforeItsFilesGo() {
    var f = flow()
    _ = f.next(after: .checked(facts(), plan, .ready))
    #expect(f.next(after: .briefsWritten([brief("p1")])) == .mark(.uncertain))
    #expect(f.next(after: .marked) == .send)
    var g = flow()
    #expect(g.next(after: .checked(facts(agents: []), plan, .ready)) == .mark(.uncertain))
    #expect(g.next(after: .marked) == .send)
}

@Test func aDefiniteFailureClearsTheMarkItLeft() {
    var f = flow()
    _ = f.next(after: .checked(facts(), plan, .ready))
    _ = f.next(after: .briefsWritten([brief("p1")]))
    _ = f.next(after: .marked)
    #expect(f.next(after: .sendFailed("mini refused")) == .resumeHere([brief("p1")]))
    #expect(f.next(after: .resumedHere(failures: [])) == .clearMark)
    let step = f.next(after: .cleared)
    #expect(outcome(step)?.outcome == "failed")
    #expect(f.next(after: .answered) == .finished)
}

// Final review 2026-12-29: a brief declined as mid-turn is retried with
// --force, not the same command that just failed.
@Test func aDeclinedBriefSuggestsForce() {
    var f = flow()
    _ = f.next(after: .checked(facts(agents: [agent("p1"), agent("p2", leaf: 1)]), plan, .ready))
    #expect(f.next(after: .briefsFailed("the agent in tab 1 pane 2 is mid-turn", written: [brief("p1")],
                                        declined: true)) == .resumeHere([brief("p1")]))
    let step = f.next(after: .resumedHere(failures: []))
    #expect(outcome(step)?.next == "zetty move api --to mini --force")
}

// Final review 2026-12-29: zettyd names the special files it skips.
@Test func skippedSpecialFilesAreNamed() {
    let left = ProjectMove.notMoved(mode: "full", skipped: ["run/a.sock", "b.fifo"])
    #expect(left == ["2 special files (sockets, pipes, devices): run/a.sock, b.fifo"])
    #expect(ProjectMove.notMoved(mode: "git", skipped: [String]()) == ["files git ignores (the copy there keeps its own)"])
}

// Final review 2026-12-29: what the landing did to the copy there is said.
@Test func theLandingSaysWhatItDidThere() {
    let notes = ProjectMove.landingNotes([
        "landing": "Stash", "saved": "zetty move m1 to laptop", "not_updated": ["heads/feature"],
    ])
    #expect(notes == [
        "the copy there had changes: stashed as \"zetty move m1 to laptop\" (git stash list)",
        "left as they were there (they had moved on): feature",
    ])
    #expect(ProjectMove.landingNotes(["landing": "CommitThenCheckOut", "saved": "0123456789abcdef"])
        == ["the copy there had changes: committed on its branch as 01234567"])
    #expect(ProjectMove.landingNotes(["mode": "sync", "deleted": 3])
        == ["3 files deleted there, as they were here"])
    var o = MoveOutcome(outcome: "moved", project: "api", from: "laptop", to: "mini",
                        sent: MoveOutcome.Sent(mode: "git", bytes: 1, files: 1, there: ["x happened"]))
    #expect(ControlCLI.moveLines(o).contains("there: x happened"))
    o.sent = nil
    #expect(!ControlCLI.moveLines(o).contains { $0.hasPrefix("there:") })
}

@Test func aRelayedLinkIsNamedAndADirectOneIsNot() {
    let relayed: [String: Any] = ["direct": false, "relay": "hkg", "latency_ms": 130]
    let note = ProjectMove.linkNote(relayed, to: "mini")
    #expect(note?.contains("Tailscale's relay in hkg (130 ms)") == true)
    #expect(note?.contains("can't reach mini directly") == true)
    #expect(note?.contains("compressed") == true)
    #expect(ProjectMove.linkNote(["direct": false, "relay": "a peer relay", "latency_ms": 9], to: "mini")?
        .contains("through a peer relay (9 ms)") == true)
    #expect(ProjectMove.linkNote(["direct": true, "latency_ms": 2], to: "mini") == nil)
    #expect(ProjectMove.linkNote(nil, to: "mini") == nil)
}

@Test func aDryRunOverARelaySaysSo() {
    var f = flow(MoveFlow.Ask(project: "api", to: "mini", dryRun: true))
    let relayed = MoveFlow.PlanAnswer.plan(mode: "git", bytes: 100, files: 3, notMoved: [], link: "through a relay")
    let step = f.next(after: .checked(facts(), relayed, .ready))
    #expect(outcome(step)?.sent?.link == "through a relay")
    #expect(outcome(step).map(ControlCLI.moveLines)?.contains("link: through a relay") == true)
}

@Test func aSentMoveSaysHowLongItTookAndWhatWentOnTheWire() {
    let sent = MoveOutcome.Sent(mode: "files", bytes: 120_000_000, files: 10,
                                seconds: 160, wireBytes: 40_000_000)
    let o = MoveOutcome(outcome: "moved", project: "api", from: "laptop", to: "mini", sent: sent)
    #expect(ControlCLI.moveLines(o).contains(
        "sent 10 files, 120000000 bytes (files) in 2m 40s, 0.75 MB/s; 40000000 bytes on the wire"))
    #expect(ProjectMove.durationText(9.4) == "9s")
    #expect(ProjectMove.durationText(3725) == "1h 2m")
    let quick = MoveOutcome.Sent(mode: "git", bytes: 4, files: 1, seconds: 0.2, wireBytes: 4)
    #expect(ControlCLI.moveLines(MoveOutcome(outcome: "moved", project: "api", from: "a", to: "b", sent: quick))
        .contains("sent 1 files, 4 bytes (git) in 0s"))
}
