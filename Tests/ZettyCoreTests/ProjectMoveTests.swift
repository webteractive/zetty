import Foundation
import Testing
import XCTest
@testable import ZettyCore

final class ProjectMoveTests: XCTestCase {

    private let home = "/Users/me"

    /// Tab 0: a split of an agent pane (leaf 0) and a shell pane (leaf 1)
    /// in a folder outside the project; tab 1: one agent pane in `web`.
    private var layout: LayoutTemplate {
        LayoutTemplate(tabs: [
            TemplateTab(root: .split(direction: .horizontal, ratio: 0.5,
                                     first: .pane(workingDir: ".", command: nil),
                                     second: .pane(workingDir: "/opt/elsewhere", command: nil))),
            TemplateTab(root: .pane(workingDir: "web", command: "npm run dev")),
        ])
    }

    private func manifest(account: String? = nil) -> MoveManifest {
        ProjectMove.manifest(
            id: "m1", name: "proj", color: "teal", icon: nil, space: "Work",
            layout: layout,
            agents: [
                MoveAgent(tab: 0, leaf: 0, harness: .claude, account: account, brief: "go on"),
                MoveAgent(tab: 1, leaf: 0, harness: .codex, account: nil, brief: "and here"),
            ],
            screens: [MoveScreen(tab: 0, leaf: 1, text: "$ make\nok\n")])
    }

    private let briefs: [Int: [Int: String]] = [
        0: [0: "/Users/me/.zetty/transfers/move-m1-0-0.md"],
        1: [0: "/Users/me/.zetty/transfers/move-m1-1-0.md"],
    ]

    private func leaves(_ node: TemplateNode) -> [(String, String?)] {
        switch node {
        case .pane(let dir, let command): return [(dir, command)]
        case .split(_, _, let first, let second): return leaves(first) + leaves(second)
        }
    }

    func testManifestRoundTrips() throws {
        let m = manifest(account: "Work")
        let back = try JSONDecoder().decode(MoveManifest.self, from: JSONEncoder().encode(m))
        XCTAssertEqual(back, m)
        XCTAssertEqual(back.version, 1)
    }

    func testTargetLayoutStartsAgentsWithReadPrompt() {
        let out = ProjectMove.targetLayout(manifest(), briefPaths: briefs, accounts: [], home: home)
        let first = leaves(out.tabs[0].root)
        let command = try! XCTUnwrap(first[0].1)
        XCTAssertTrue(command.hasPrefix("claude '"), command)
        XCTAssertTrue(command.contains("/Users/me/.zetty/transfers/move-m1-0-0.md"), command)
        XCTAssertTrue(command.contains("Read the handoff brief at"), command)
        let second = leaves(out.tabs[1].root)
        XCTAssertTrue(second[0].1!.hasPrefix("codex '"), second[0].1!)
        XCTAssertEqual(second[0].0, "web")
    }

    func testAccountFallsBackToDefault() {
        let work = AgentAccount(id: "work", name: "Work", directory: "~/.zetty/accounts/work")
        let named = ProjectMove.targetLayout(manifest(account: "work"), briefPaths: briefs,
                                             accounts: [work], home: home)
        let command = leaves(named.tabs[0].root)[0].1!
        XCTAssertTrue(command.hasPrefix("CLAUDE_CONFIG_DIR='/Users/me/.zetty/accounts/work' claude '"), command)
        let missing = ProjectMove.targetLayout(manifest(account: "Personal"), briefPaths: briefs,
                                               accounts: [work], home: home)
        XCTAssertTrue(leaves(missing.tabs[0].root)[0].1!.hasPrefix("claude '"))
    }

    func testOutsideRootPaneOpensAtRoot() {
        let out = ProjectMove.targetLayout(manifest(), briefPaths: briefs, accounts: [], home: home)
        let first = leaves(out.tabs[0].root)
        XCTAssertEqual(first[1].0, ".")
        XCTAssertNil(first[1].1, "a shell pane starts nothing")
        let relocated = ProjectMove.relocatedPanes(layout)
        XCTAssertEqual(relocated.map(\.tab), [0])
        XCTAssertEqual(relocated.map(\.leaf), [1])
        XCTAssertEqual(relocated.map(\.workingDir), ["/opt/elsewhere"])
    }

    func testRefusesHomeScratchAndClones() {
        XCTAssertNotNil(ProjectMove.refusal(rootPath: home, isHome: true, isScratch: false, isClone: false))
        XCTAssertNotNil(ProjectMove.refusal(rootPath: home, isHome: false, isScratch: true, isClone: false))
        XCTAssertNotNil(ProjectMove.refusal(rootPath: "/Users/me/.zetty/clones/x", isHome: false,
                                            isScratch: false, isClone: true))
        XCTAssertNil(ProjectMove.refusal(rootPath: "/Users/me/AI/x", isHome: false, isScratch: false,
                                         isClone: false))
    }

    func testShellScreensTravel() throws {
        let back = try JSONDecoder().decode(MoveManifest.self, from: JSONEncoder().encode(manifest()))
        XCTAssertEqual(back.screens, [MoveScreen(tab: 0, leaf: 1, text: "$ make\nok\n")])
        let old = #"{"version":1,"id":"m","name":"p","layout":{"tabs":[]},"agents":[]}"#
        XCTAssertEqual(try JSONDecoder().decode(MoveManifest.self, from: Data(old.utf8)).screens, [])
    }

    func testExitCodes() {
        XCTAssertEqual(MoveOutcome.exitCode("moved"), 0)
        XCTAssertEqual(MoveOutcome.exitCode("planned"), 0)
        XCTAssertEqual(MoveOutcome.exitCode("refused"), 1)
        XCTAssertEqual(MoveOutcome.exitCode("failed"), 1)
        XCTAssertEqual(MoveOutcome.exitCode("uncertain"), 3)
    }

    func testMoveMarkDecodesAbsentAsNil() throws {
        let old = #"{"name":"p","rootPath":"/Users/me/p"}"#
        XCTAssertNil(try JSONDecoder().decode(Project.self, from: Data(old.utf8)).moved)
        var p = Project(name: "p", rootPath: "/Users/me/p")
        p.moved = ProjectMoveMark(state: .moved, machine: "mini", machineID: "n-2",
                                  at: Date(timeIntervalSince1970: 1_000), id: "m1")
        let back = try JSONDecoder().decode(Project.self, from: JSONEncoder().encode(p))
        XCTAssertEqual(back.moved, p.moved)
        let plain = String(decoding: try JSONEncoder().encode(Project(name: "p", rootPath: "/x")), as: UTF8.self)
        XCTAssertFalse(plain.contains("moved"), "an unmoved project is written as before")
    }

    func testOutcomeEncodesForAgents() throws {
        let o = MoveOutcome(outcome: "refused", project: "proj", from: "laptop", to: "mini",
                            reason: "mini has too little room", next: "zetty move proj --to mini")
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(o)) as! [String: Any]
        XCTAssertEqual(json["outcome"] as? String, "refused")
        XCTAssertEqual(json["next"] as? String, "zetty move proj --to mini")
        XCTAssertEqual(json["notMoved"] as? [String], [])
    }
}

// MARK: - The sidebar (Task 9)

private func mac(_ name: String, _ state: RemoteMachine.State, commands: Bool = true,
                 moves: Bool = true) -> RemoteMachine {
    var m = RemoteMachine(stableID: "id-\(name)", name: name, state: state, lastSeen: nil, workspace: nil)
    m.takesCommands = commands
    m.takesMoves = moves
    return m
}

/// "Move to ▸" lists the online Macs, by name; one that can't take a move
/// shows disabled with what to turn on there.
@Test func menuListsOnlineMacsThatTakeMoves() {
    let menu = ProjectMove.moveMenu([
        mac("studio", .online),
        mac("air", .offline),
        mac("mini", .online, commands: false),
        mac("old", .online, moves: false),
        mac("beam", .connecting),
    ])
    #expect(menu == [
        ProjectMove.MoveMenuEntry(name: "mini", enabled: false, note: "turn on zetty-serve there"),
        ProjectMove.MoveMenuEntry(name: "old", enabled: false, note: "update Zetty there"),
        ProjectMove.MoveMenuEntry(name: "studio", enabled: true, note: nil),
    ])
    #expect(menu[0].title == "mini — turn on zetty-serve there")
    #expect(menu[2].title == "studio")
}

@Test func wakeWarningText() {
    #expect(ProjectMove.wakeWarning(machine: "mini", time: "10:42")
        == "Moved to mini at 10:42. Working here is fine: moving it back from mini commits or stashes "
        + "this copy's changes (git) or refuses (no git).")
}

/// The row's tag: where it went, or that a move needs looking at.
@Test func rowTagSaysWhereItWent() {
    let at = Date(timeIntervalSince1970: 0)
    #expect(ProjectMove.rowTag(nil, movingTo: nil) == nil)
    #expect(ProjectMove.rowTag(nil, movingTo: "mini") == .init(text: "Moving to mini…", attention: false))
    let moved = ProjectMoveMark(state: .moved, machine: "mini", machineID: "", at: at, id: "m")
    #expect(ProjectMove.rowTag(moved, movingTo: nil) == .init(text: "Moved to mini", attention: false))
    let unsure = ProjectMoveMark(state: .uncertain, machine: "mini", machineID: "", at: at, id: "m")
    #expect(ProjectMove.rowTag(unsure, movingTo: nil) == .init(text: "May be on mini", attention: true))
    let failed = ProjectMoveMark(state: .failed, machine: "mini", machineID: "", at: at, id: "m")
    #expect(ProjectMove.rowTag(failed, movingTo: nil) == .init(text: "Move failed", attention: true))
}

/// A remembered Mac from before moves reads as not taking them.
@Test func aSavedMacWithoutTheFieldTakesNoMoves() throws {
    let saved = #"{"stableID":"x","name":"mini","state":{"online":{}}}"#
    let m = try JSONDecoder().decode(RemoteMachine.self, from: Data(saved.utf8))
    #expect(!m.takesMoves)
}

/// Two-Mac run 2026-12-29: zettyd dials the other Mac's Zetty device, which
/// its display name does not name (the Mac's own Tailscale device has that
/// name, and is refused as "not a Zetty"): the move gives it the address.
@Test func aMoveDialsTheOtherZettysAddressNotItsName() {
    var laptop = mac("Laptop", .online)
    laptop.address = "192.0.2.9"
    #expect(ProjectMove.serverPeer(for: "laptop", in: [laptop], now: Date()) == .success("192.0.2.9"))
    #expect(ProjectMove.serverPeer(for: "id-Laptop", in: [laptop], now: Date()) == .success("192.0.2.9"))
    if case .failure(let why) = ProjectMove.serverPeer(for: "air", in: [laptop], now: Date()) {
        #expect(why.message.contains("no other Mac named 'air'"))
    } else {
        Issue.record("an unknown Mac must be refused")
    }
}
