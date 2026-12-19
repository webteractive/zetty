import Foundation
import Testing
@testable import ZettyCore

@Test func aLocalCallRunsTheVerbWithItsArguments() {
    let plan = ServerAppCalls.plan(verb: "focus", argv: ["--pane", "ab12"], cwd: "/Users/me/code",
                                   pane: "c82e9d78c1214f719c9f35468e8e08d7", origin: "local")
    #expect(plan == .run(arguments: ["focus", "--pane", "ab12"], cwd: "/Users/me/code",
                         surface: "C82E9D78-C121-4F71-9C9F-35468E8E08D7", answerFirst: false))
}

/// The caller's pane is the server's id (32 hex digits); today's command
/// knows "this pane" by `ZETTY_SURFACE`, the same UUID with dashes.
@Test func theCallersPaneBecomesItsSurface() {
    #expect(ServerAppCalls.surface(fromPane: "c82e9d78c1214f719c9f35468e8e08d7")
        == "C82E9D78-C121-4F71-9C9F-35468E8E08D7")
    #expect(ServerAppCalls.surface(fromPane: "C82E9D78-C121-4F71-9C9F-35468E8E08D7")
        == "C82E9D78-C121-4F71-9C9F-35468E8E08D7")
    #expect(ServerAppCalls.surface(fromPane: "c82e9d78") == nil)
    #expect(ServerAppCalls.surface(fromPane: nil) == nil)
}

/// Other Macs keep their own path (and `RemoteRunPolicy`) until Tailscale
/// moves into the server: a call relayed over SSH or from a tailnet peer is
/// never run.
@Test func aCallFromAnotherMachineIsRefused() {
    for origin in ["relayed", "peer", "something-new"] {
        guard case .refuse(let why) = ServerAppCalls.plan(verb: "focus", argv: ["--pane", "ab"], cwd: nil,
                                                          pane: nil, origin: origin) else {
            Issue.record("\(origin) was not refused"); continue
        }
        #expect(why.contains("this Mac"), "\(why)")
    }
}

/// Only the window verbs reach the app this way.
@Test func aVerbThatIsNotTheAppsIsRefused() {
    #expect(ServerAppCalls.plan(verb: "close", argv: ["--force"], cwd: nil, pane: nil, origin: "local")
        != .run(arguments: ["close", "--force"], cwd: nil, surface: nil, answerFirst: false))
    if case .run = ServerAppCalls.plan(verb: "close", argv: [], cwd: nil, pane: nil, origin: "local") {
        Issue.record("close ran")
    }
}

/// The app is gone once `quit` runs, so its caller is answered first; its
/// help prints and quits nothing, so that is answered with what it prints.
@Test func quitIsAnsweredFirst() {
    #expect(ServerAppCalls.plan(verb: "quit", argv: [], cwd: nil, pane: nil, origin: "local")
        == .run(arguments: ["quit"], cwd: nil, surface: nil, answerFirst: true))
    #expect(ServerAppCalls.plan(verb: "quit", argv: ["--help"], cwd: nil, pane: nil, origin: "local")
        == .run(arguments: ["quit", "--help"], cwd: nil, surface: nil, answerFirst: false))
}

/// `zetty-rs` puts its own name before an error; the app's command's own
/// prefix would make it say "zetty-rs: Zetty: …".
@Test func anErrorDropsTheCommandsOwnPrefix() {
    #expect(ServerAppCalls.errorText(stderr: "Zetty: no pane matches id \"zz\"\n") == "no pane matches id \"zz\"")
    #expect(ServerAppCalls.errorText(stderr: "  plain words \n") == "plain words")
    #expect(ServerAppCalls.errorText(stderr: "\n") == nil)
}
