import Foundation
import Testing
@testable import ZettyCore

/// `zetty remote run <machine> <verb> …`: the verb is parsed by its normal
/// code, then checked and wrapped for the other Mac. A refusal sends nothing.

@Test func aVerbIsWrappedForTheMachine() {
    let (exit, recorder) = runIsolated(["remote", "run", "mini", "close", "--pane", "ab12cd34", "--force"])
    #expect(exit == 1) // the recorder answers .error
    #expect(recorder.requests == [.remoteRun(machine: "mini",
        request: .close(target: .pane("ab12cd34"), wholeTab: false, force: true))])
}

@Test func cliOnlyVerbsAreRefusedWithoutSending() {
    for verb in [["zmx", "list"], ["run", "work"], ["attach", "1.2.3.4:ab"], ["remote", "list"],
                 ["version"], ["--version"], ["-v"]] {
        let (exit, recorder) = runIsolated(["remote", "run", "mini"] + verb)
        #expect(exit == 1, "\(verb)")
        #expect(recorder.requests.isEmpty, "\(verb)")
    }
}

@Test func focusedTargetIsRefusedWithoutSending() {
    #expect(runIsolated(["remote", "run", "mini", "close"]).recorder.requests.isEmpty)
    #expect(runIsolated(["remote", "run", "mini", "new-tab"]).recorder.requests.isEmpty)
    #expect(runIsolated(["remote", "run", "mini", "send", "--pane", "ab12", "x"]).recorder.requests.isEmpty)
}

@Test func relativePathIsRefusedWithoutSending() {
    let (exit, recorder) = runIsolated(["remote", "run", "mini", "add-project", "./x"])
    #expect(exit == 1 && recorder.requests.isEmpty)
    #expect(runIsolated(["remote", "run", "mini", "view", "notes.md"]).recorder.requests.isEmpty)
}

@Test func tildePathTravelsUnexpanded() {
    let recorder = runIsolated(["remote", "run", "mini", "add-project", "~/Code/api"]).recorder
    #expect(recorder.requests == [.remoteRun(machine: "mini",
        request: .addProject(path: "~/Code/api", name: nil, space: nil, focus: false))])
}

@Test func thisMacsHomeTravelsAsTilde() {
    let recorder = runIsolated(["remote", "run", "mini", "add-project", NSHomeDirectory() + "/Code/api"]).recorder
    #expect(recorder.requests == [.remoteRun(machine: "mini",
        request: .addProject(path: "~/Code/api", name: nil, space: nil, focus: false))])
}

@Test func remoteHelpSendsNothing() {
    let (exit, recorder) = runIsolated(["remote", "run", "mini", "split", "--help"])
    #expect(exit == 0 && recorder.requests.isEmpty)
    #expect(recorder.output.contains("split"))
}

@Test func remoteRunWithoutAVerbIsUsage() {
    #expect(runIsolated(["remote", "run", "mini"]).exit == 2)
    #expect(runIsolated(["remote", "run"]).exit == 2)
}

@Test func localVerbsAreUnchanged() {
    // Locally a pane verb still defaults to the focused pane.
    #expect(runIsolated(["capture"]).recorder.requests == [.capture(target: .focused, lines: nil)])
    let local = runIsolated(["add-project", "x"]).recorder.requests
    #expect(local.count == 1)
    if case .addProject(let path, _, _, _)? = local.first { #expect(path.hasPrefix("/")) }
}
