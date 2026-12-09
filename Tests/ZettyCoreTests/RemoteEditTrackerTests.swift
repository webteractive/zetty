import Foundation
import Testing
@testable import ZettyCore

/// What the window marks as pending while another Mac carries out an edit,
/// and the new pane it follows once that Mac's snapshot shows it.

private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

private func pane(_ id: String) -> StatusSnapshot.Pane {
    StatusSnapshot.Pane(id: id, title: nil, cwd: nil, tool: nil, agentStatus: nil, isFocused: false, live: true)
}

private func project(_ tabs: [[String]], hibernated: Bool = false) -> StatusSnapshot.Project {
    .init(name: "api", isActive: false, hibernated: hibernated, id: "id-api",
          tabs: tabs.map { .init(title: "t", isActive: false, panes: $0.map(pane)) })
}

@Test func secondPressOnAPendingMarkIsRefused() {
    var tracker = RemoteEditTracker()
    let before = project([["ab12cd34"]])
    let first = tracker.begin(.closePane(pane: "ab12cd34"), mark: .pane("ab12cd34"), project: before, now: t0)
    let second = tracker.begin(.closePane(pane: "ab12cd34"), mark: .pane("ab12cd34"), project: before, now: t0)
    #expect(first)
    #expect(!second)
    #expect(tracker.pending == [.pane("ab12cd34")])
}

@Test func closeResolvesWhenThePaneIsGone() {
    var tracker = RemoteEditTracker()
    let before = project([["ab12cd34", "ef56ab78"]])
    _ = tracker.begin(.closePane(pane: "ab12cd34"), mark: .pane("ab12cd34"), project: before, now: t0)
    _ = tracker.answered(.pane("ab12cd34"), .ok, now: t0)
    let seen1 = tracker.saw(before, now: t0)
    #expect(seen1 == nil)
    #expect(tracker.pending == [.pane("ab12cd34")])
    let seen2 = tracker.saw(project([["ef56ab78"]]), now: t0)
    #expect(seen2 == nil)
    #expect(tracker.pending.isEmpty)
}

@Test func closeTabWaitsForAllItsPanes() {
    var tracker = RemoteEditTracker()
    let before = project([["aaaaaaaa", "bbbbbbbb"], ["cccccccc"]])
    _ = tracker.begin(.closeTab(pane: "aaaaaaaa"), mark: .tab("aaaaaaaa"), project: before, now: t0)
    _ = tracker.answered(.tab("aaaaaaaa"), .ok, now: t0)
    _ = tracker.saw(project([["bbbbbbbb"], ["cccccccc"]]), now: t0)
    #expect(tracker.pending == [.tab("aaaaaaaa")])
    _ = tracker.saw(project([["cccccccc"]]), now: t0)
    #expect(tracker.pending.isEmpty)
}

@Test func newTabFollowsTheAnsweredPane() {
    var tracker = RemoteEditTracker()
    let before = project([["ab12cd34"]])
    _ = tracker.begin(.newTab, mark: .project, project: before, now: t0)
    _ = tracker.answered(.project, .pane("ef56ab78"), now: t0)
    let seen3 = tracker.saw(before, now: t0)
    #expect(seen3 == nil)
    let seen4 = tracker.saw(project([["ab12cd34"], ["ef56ab78"]]), now: t0)
    #expect(seen4 == "ef56ab78")
    #expect(tracker.pending.isEmpty)
}

/// The serving Mac publishes on change, so its snapshot can beat the answer;
/// nothing guarantees another snapshot soon after, so the answer itself
/// follows the pane the last snapshot already showed.
@Test func followWorksWhenSnapshotCameFirst() {
    var tracker = RemoteEditTracker()
    let before = project([["ab12cd34"]])
    let after = project([["ab12cd34", "ef56ab78"]])
    _ = tracker.begin(.split(pane: "ab12cd34", vertical: true), mark: .pane("ab12cd34"), project: before, now: t0)
    let early = tracker.saw(after, now: t0)
    #expect(early == nil)
    let followed = tracker.answered(.pane("ab12cd34"), .pane("ef56ab78"), now: t0)
    #expect(followed == "ef56ab78")
    #expect(tracker.pending.isEmpty)
}

@Test func errorClearsPendingAtOnce() {
    var tracker = RemoteEditTracker()
    let before = project([["ab12cd34"]])
    _ = tracker.begin(.closePane(pane: "ab12cd34"), mark: .pane("ab12cd34"), project: before, now: t0)
    _ = tracker.answered(.pane("ab12cd34"), .error("the link to mini dropped"), now: t0)
    #expect(tracker.pending.isEmpty)
    let seen7 = tracker.saw(before, now: t0)
    #expect(seen7 == nil)
}

@Test func restartResolvesOnItsAnswer() {
    var tracker = RemoteEditTracker()
    _ = tracker.begin(.restartAgent(pane: "ab12cd34"), mark: .pane("ab12cd34"), project: project([["ab12cd34"]]), now: t0)
    _ = tracker.answered(.pane("ab12cd34"), .ok, now: t0)
    #expect(tracker.pending.isEmpty)
}

@Test func followGivesUpAfterTheWait() {
    var tracker = RemoteEditTracker()
    let before = project([["ab12cd34"]])
    _ = tracker.begin(.newTab, mark: .project, project: before, now: t0)
    _ = tracker.answered(.project, .pane("ef56ab78"), now: t0)
    tracker.expire(now: t0.addingTimeInterval(RemoteEditTracker.followWait - 0.1))
    #expect(tracker.pending == [.project])
    tracker.expire(now: t0.addingTimeInterval(RemoteEditTracker.followWait + 0.1))
    #expect(tracker.pending.isEmpty)
    let seen8 = tracker.saw(project([["ab12cd34"], ["ef56ab78"]]), now: t0.addingTimeInterval(6))
    #expect(seen8 == nil)
}

/// A command still on its way may take up to the CLI's two minutes; its
/// mark stays until the answer, which always comes (an error at worst).
@Test func anUnansweredCommandDoesNotExpire() {
    var tracker = RemoteEditTracker()
    _ = tracker.begin(.closePane(pane: "ab12cd34"), mark: .pane("ab12cd34"), project: project([["ab12cd34"]]), now: t0)
    tracker.expire(now: t0.addingTimeInterval(60))
    #expect(tracker.pending == [.pane("ab12cd34")])
}

@Test func hibernateAndWakeResolveOnTheFlag() {
    var tracker = RemoteEditTracker()
    let awake = project([["ab12cd34"]])
    _ = tracker.begin(.hibernate, mark: .project, project: awake, now: t0)
    _ = tracker.answered(.project, .ok, now: t0)
    _ = tracker.saw(awake, now: t0)
    #expect(tracker.pending == [.project])
    let asleep = project([], hibernated: true)
    _ = tracker.saw(asleep, now: t0)
    #expect(tracker.pending.isEmpty)

    _ = tracker.begin(.wake, mark: .project, project: asleep, now: t0)
    _ = tracker.answered(.project, .ok, now: t0)
    _ = tracker.saw(project([], hibernated: false), now: t0)
    #expect(tracker.pending == [.project])
    _ = tracker.saw(awake, now: t0)
    #expect(tracker.pending.isEmpty)
}

/// ⌘T twice opens two tabs, as it does locally: a new tab has no target
/// that a second press could hit again, so each gets a mark of its own.
@Test func eachNewTabGetsItsOwnMark() {
    var tracker = RemoteEditTracker()
    let before = project([["ab12cd34"]])
    let first = tracker.mark(for: .newTab, in: before)
    let second = tracker.mark(for: .newTab, in: before)
    #expect(first != second)
    let a = tracker.begin(.newTab, mark: first, project: before, now: t0)
    let b = tracker.begin(.newTab, mark: second, project: before, now: t0)
    #expect(a && b)
    #expect(tracker.mark(for: .closeTab(pane: "ab12cd34"), in: before) == .tab("ab12cd34"))
    #expect(tracker.mark(for: .hibernate, in: before) == .project)
}

/// A pane whose whole tab is already closing is pending too: a ⌘W on it
/// would only come back "not found".
@Test func aPaneInAClosingTabIsPending() {
    var tracker = RemoteEditTracker()
    let before = project([["aaaaaaaa", "bbbbbbbb"], ["cccccccc"]])
    _ = tracker.begin(.closeTab(pane: "aaaaaaaa"), mark: .tab("aaaaaaaa"), project: before, now: t0)
    let inside = tracker.begin(.closePane(pane: "bbbbbbbb"), mark: .pane("bbbbbbbb"), project: before, now: t0)
    let elsewhere = tracker.begin(.closePane(pane: "cccccccc"), mark: .pane("cccccccc"), project: before, now: t0)
    #expect(!inside)
    #expect(elsewhere)
}

/// A broken-out pane keeps its id, so "it appeared" would be true before the
/// break. It is followed once it sits in a tab of its own.
@Test func breakFollowsThePaneToItsNewTab() {
    var tracker = RemoteEditTracker()
    let before = project([["aaaaaaaa", "bbbbbbbb"]])
    _ = tracker.begin(.breakPane(pane: "bbbbbbbb"), mark: .pane("bbbbbbbb"), project: before, now: t0)
    let unchanged = tracker.saw(before, now: t0)
    #expect(unchanged == nil)
    let early = tracker.answered(.pane("bbbbbbbb"), .pane("bbbbbbbb"), now: t0)
    #expect(early == nil)
    #expect(tracker.pending == [.pane("bbbbbbbb")])
    let moved = tracker.saw(project([["aaaaaaaa"], ["bbbbbbbb"]]), now: t0)
    #expect(moved == "bbbbbbbb")
    #expect(tracker.pending.isEmpty)
}

@Test func breakFollowsWhenTheSnapshotCameFirst() {
    var tracker = RemoteEditTracker()
    let before = project([["aaaaaaaa", "bbbbbbbb"]])
    _ = tracker.begin(.breakPane(pane: "bbbbbbbb"), mark: .pane("bbbbbbbb"), project: before, now: t0)
    let early = tracker.saw(project([["aaaaaaaa"], ["bbbbbbbb"]]), now: t0)
    #expect(early == nil)
    let followed = tracker.answered(.pane("bbbbbbbb"), .pane("bbbbbbbb"), now: t0)
    #expect(followed == "bbbbbbbb")
}
