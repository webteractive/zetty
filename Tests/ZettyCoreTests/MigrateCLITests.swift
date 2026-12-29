import Foundation
import Testing
@testable import ZettyCore

/// `zetty migrate` from the command line (spec 2026-12-28-zetty-migrate-design.md).

@Test func migrateParsesItsTargets() {
    let cases: [([String], ControlRequest)] = [
        (["migrate"], .serverMigrate(pane: nil, project: nil, force: false, dryRun: false)),
        (["migrate", "--all"], .serverMigrate(pane: nil, project: nil, force: false, dryRun: false)),
        (["migrate", "--project", "web", "--dry-run"], .serverMigrate(pane: nil, project: "web", force: false, dryRun: true)),
        (["migrate", "ab12", "--force", "--json"], .serverMigrate(pane: "ab12", project: nil, force: true, dryRun: false)),
    ]
    for (arguments, expected) in cases {
        // No asking pane, whatever pane the suite itself runs in.
        let (_, recorder) = ControlCLI.$environment.withValue([:]) { runIsolated(arguments) }
        #expect(recorder.requests == [expected], "\(arguments)")
    }
}

/// The pane it runs in is named, so the app never moves it.
@Test func migrateNamesTheAskingPane() {
    let id = "C82E9D78-C121-4F71-9C9F-35468E8E08D7"
    let (_, recorder) = ControlCLI.$environment.withValue(["ZETTY_SURFACE": id]) {
        runIsolated(["migrate", "--dry-run"])
    }
    #expect(recorder.requests == [.serverMigrate(pane: nil, project: nil, dryRun: true, asker: id)])
}

@Test func migrateRefusesTwoTargets() {
    for arguments in [["migrate", "--all", "ab12"], ["migrate", "--project"], ["migrate", "ab12", "cd34"],
                      ["migrate", "--project", "web", "ab12"], ["migrate", "--bogus"]] {
        let (exit, recorder) = runIsolated(arguments)
        #expect(recorder.requests.isEmpty, "\(arguments) sent \(recorder.requests)")
        #expect(exit == 2, "\(arguments)")
    }
}

@Test func migrateHasItsOwnHelp() {
    let (exit, recorder) = runIsolated(["migrate", "--help"])
    #expect(exit == 0)
    #expect(recorder.requests.isEmpty)
    #expect(recorder.output.contains("usage: zetty migrate"))
}

@Test func migrateIsAWindowVerb() {
    #expect(ServerAppCalls.plan(verb: "migrate", argv: ["--dry-run"], cwd: nil, origin: "local")
        == .run(arguments: ["migrate", "--dry-run"], cwd: nil))
}

/// Through zetty-rs the app runs `zetty migrate` itself, with its own
/// environment: the caller's pane goes along as `--asker`.
@Test func migrateFromZettyRsCarriesTheAskingPane() {
    #expect(ServerAppCalls.plan(verb: "migrate", argv: ["--dry-run"], cwd: nil, pane: "c82e9d78-c121", origin: "local")
        == .run(arguments: ["migrate", "--dry-run", "--asker", "c82e9d78-c121"], cwd: nil))
    // Other verbs never read the caller's pane.
    #expect(ServerAppCalls.plan(verb: "view", argv: ["a"], cwd: nil, pane: "c82e9d78-c121", origin: "local")
        == .run(arguments: ["view", "a"], cwd: nil))
}

@Test func anAskerFlagWinsOverTheEnvironment() {
    setenv("ZETTY_SURFACE", "from-env", 1)
    defer { unsetenv("ZETTY_SURFACE") }
    let (_, recorder) = runIsolated(["migrate", "--asker", "from-flag"])
    #expect(recorder.requests == [.serverMigrate(pane: nil, project: nil, asker: "from-flag")])
}
