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
        let (_, recorder) = runIsolated(arguments)
        #expect(recorder.requests == [expected], "\(arguments)")
    }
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
