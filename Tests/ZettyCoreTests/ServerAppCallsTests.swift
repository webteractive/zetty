import Foundation
import Testing
@testable import ZettyCore

@Test func aLocalCallRunsTheVerbWithItsArguments() {
    let plan = ServerAppCalls.plan(verb: "focus", argv: ["--pane", "ab12"], cwd: "/Users/me/code", origin: "local")
    #expect(plan == .run(arguments: ["focus", "--pane", "ab12"], cwd: "/Users/me/code"))
}

/// Other Macs keep their own path (and `RemoteRunPolicy`) until Tailscale
/// moves into the server: a call relayed over SSH or from a tailnet peer is
/// never run.
@Test func aCallFromAnotherMachineIsRefused() {
    for origin in ["relayed", "peer", "something-new"] {
        guard case .refuse(let why) = ServerAppCalls.plan(verb: "focus", argv: ["--pane", "ab"], cwd: nil,
                                                          origin: origin) else {
            Issue.record("\(origin) was not refused"); continue
        }
        #expect(why.contains("this Mac"), "\(why)")
    }
}

/// Only the window verbs reach the app this way.
@Test func aVerbThatIsNotTheAppsIsRefused() {
    if case .run = ServerAppCalls.plan(verb: "close", argv: [], cwd: nil, origin: "local") {
        Issue.record("close ran")
    }
}

/// `quit` runs like any verb and is answered with what it did, so a refusal
/// (busy panes, bad flags) reaches the caller; the server counts the app
/// going mid-`quit` as the quit done.
@Test func quitIsAnsweredWithWhatItDid() {
    #expect(ServerAppCalls.plan(verb: "quit", argv: ["--kill-sessions"], cwd: nil, origin: "local")
        == .run(arguments: ["quit", "--kill-sessions"], cwd: nil))
}

/// `zetty-rs` puts its own name before an error; the app's command's own
/// prefix would make it say "zetty-rs: Zetty: …".
@Test func anErrorDropsTheCommandsOwnPrefix() {
    #expect(ServerAppCalls.errorText(stderr: "Zetty: no pane matches id \"zz\"\n") == "no pane matches id \"zz\"")
    #expect(ServerAppCalls.errorText(stderr: "  plain words \n") == "plain words")
    #expect(ServerAppCalls.errorText(stderr: "\n") == nil)
}

/// `zetty config` goes through untouched: options before the key, the value
/// verbatim, so the app's own parser sees what the caller typed.
@Test func configRunsWithItsArgumentsUntouched() {
    #expect(ServerAppCalls.plan(verb: "config", argv: ["set", "--project", "web", "agent.claude", "claude --resume"],
                                cwd: nil, origin: "local")
        == .run(arguments: ["config", "set", "--project", "web", "agent.claude", "claude --resume"], cwd: nil))
}
