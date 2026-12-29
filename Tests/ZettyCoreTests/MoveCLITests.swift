import Foundation
import Testing
@testable import ZettyCore

/// `zetty move` from the command line (spec 2026-12-28-move-work-between-macs-design.md).

/// `runIsolated` with `environment` as the CLI's, never this process's.
private func runMove(_ arguments: [String], environment: [String: String] = [:]) -> (exit: Int32, recorder: Recorder) {
    ControlCLI.$environment.withValue(environment) { runIsolated(arguments) }
}

private func briefFile(_ text: String) throws -> URL {
    let file = FileManager.default.temporaryDirectory.appendingPathComponent("brief-\(UUID().uuidString).md")
    try text.write(to: file, atomically: true, encoding: .utf8)
    return file
}

@Test func parsesMove() throws {
    let file = try briefFile("my brief")
    defer { try? FileManager.default.removeItem(at: file) }
    let (exit, recorder) = runMove(["move", "api", "--to", "mini", "--dry-run", "--force",
                                        "--brief", file.path, "--json"])
    #expect(recorder.requests == [.moveProject(project: "api", to: "mini", dryRun: true, force: true,
                                               brief: "my brief", asker: nil)])
    _ = exit
    let (_, plain) = runMove(["move", "api", "--to", "mini"])
    #expect(plain.requests == [.moveProject(project: "api", to: "mini")])
}

@Test func moveWithoutToIsUsage() {
    for arguments in [["move", "api"], ["move", "--to", "mini"], ["move", "api", "--to"],
                      ["move", "api", "--to", "mini", "--bogus"], ["move", "api", "web", "--to", "mini"],
                      ["move", "api", "--to", "mini", "--brief", "/no/such/brief.md"]] {
        let (exit, recorder) = runMove(arguments)
        #expect(exit == 2, "\(arguments)")
        #expect(recorder.requests.isEmpty, "\(arguments) sent \(recorder.requests)")
    }
}

@Test func aBriefOverOneMiBIsUsage() throws {
    let file = try briefFile(String(repeating: "x", count: (1 << 20) + 1))
    defer { try? FileManager.default.removeItem(at: file) }
    let (exit, recorder) = runMove(["move", "api", "--to", "mini", "--brief", file.path])
    #expect(exit == 2)
    #expect(recorder.requests.isEmpty)
}

@Test func moveResumeParses() {
    let (_, recorder) = runMove(["move", "--resume", "api", "--json"])
    #expect(recorder.requests == [.moveResume(project: "api")])
    for arguments in [["move", "--resume"], ["move", "--resume", "api", "--to", "mini"]] {
        let (exit, recorder) = runMove(arguments)
        #expect(exit == 2, "\(arguments)")
        #expect(recorder.requests.isEmpty)
    }
}

/// The pane it runs in is named (`ZETTY_PANE`, else `ZETTY_SURFACE`): an
/// agent moving its own project must bring its own brief.
@Test func moveNamesTheAskingPane() {
    let (_, bySurface) = runMove(["move", "api", "--to", "mini"], environment: ["ZETTY_SURFACE": "from-surface"])
    #expect(bySurface.requests == [.moveProject(project: "api", to: "mini", asker: "from-surface")])
    let (_, byPane) = runMove(["move", "api", "--to", "mini"],
                              environment: ["ZETTY_PANE": "from-pane", "ZETTY_SURFACE": "from-surface"])
    #expect(byPane.requests == [.moveProject(project: "api", to: "mini", asker: "from-pane")])
    let (_, byFlag) = runMove(["move", "api", "--to", "mini", "--asker", "from-flag"],
                              environment: ["ZETTY_PANE": "from-pane"])
    #expect(byFlag.requests == [.moveProject(project: "api", to: "mini", asker: "from-flag")])
}

/// Through `remote run` this Mac's pane is never sent: it means nothing there.
@Test func aRemoteMoveSendsNoAsker() {
    let (_, recorder) = runMove(["remote", "run", "mini", "move", "api", "--to", "laptop"],
                                environment: ["ZETTY_PANE": "from-pane"])
    #expect(recorder.requests == [.remoteRun(machine: "mini", request: .moveProject(project: "api", to: "laptop"))])
}

@Test func exitCodeFollowsOutcome() {
    for (outcome, code) in [("moved", Int32(0)), ("planned", 0), ("refused", 1), ("failed", 1), ("uncertain", 3)] {
        let answer = MoveOutcome(outcome: outcome, project: "api", from: "laptop", to: "mini",
                                 reason: outcome == "moved" ? nil : "why")
        let exit = ControlCLI.$environment.withValue([:]) {
            ControlCLI.$transport.withValue(ControlTransport { _ in .move(answer) }) {
                ControlCLI.run(["move", "api", "--to", "mini", "--json"])
            }
        }
        #expect(exit == code, "\(outcome)")
    }
}

@Test func moveResponseRoundTrips() throws {
    let answer = ControlResponse.move(MoveOutcome(outcome: "uncertain", project: "api", from: "laptop",
                                                  to: "mini", reason: "may have moved; check mini"))
    #expect(try JSONDecoder().decode(ControlResponse.self, from: JSONEncoder().encode(answer)) == answer)
}

@Test func moveHasItsOwnHelp() {
    let (exit, recorder) = runMove(["move", "--help"])
    #expect(exit == 0)
    #expect(recorder.requests.isEmpty)
    #expect(recorder.output.contains("usage: zetty move"))
}

/// Through zetty-rs the app runs `zetty move` itself: the caller's pane
/// goes along as `--asker`.
@Test func moveIsAWindowVerbCarryingTheAsker() {
    #expect(ServerAppCalls.plan(verb: "move", argv: ["api", "--to", "mini"], cwd: nil, pane: "p1", origin: "local")
        == .run(arguments: ["move", "api", "--to", "mini", "--asker", "p1"], cwd: nil))
}

/// Two-Mac run 2026-12-29: Zetty quit mid-move and the CLI said "no response"
/// with exit 1, as if nothing had happened. The move was under way: it may
/// have landed, so the answer is uncertain (3). An app it never reached is
/// still a plain failure.
@Test func anAppThatGoesQuietMidMoveIsUncertain() {
    func run(_ response: ControlResponse, _ arguments: [String]) -> Int32 {
        ControlCLI.$environment.withValue([:]) {
            ControlCLI.$transport.withValue(ControlTransport { _ in response }) { ControlCLI.run(arguments) }
        }
    }
    let quiet = ControlResponse.error(ControlCLI.noResponse)
    #expect(run(quiet, ["move", "api", "--to", "mini"]) == 3)
    #expect(run(quiet, ["move", "api", "--to", "mini", "--json"]) == 3)
    // Nothing moves in a plan or a resume.
    #expect(run(quiet, ["move", "api", "--to", "mini", "--dry-run"]) == 1)
    #expect(run(quiet, ["move", "--resume", "api"]) == 1)
    #expect(run(.error("cannot reach zetty at /x — is the app running?"), ["move", "api", "--to", "mini"]) == 1)
}
