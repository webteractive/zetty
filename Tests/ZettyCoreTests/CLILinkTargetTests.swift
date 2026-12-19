import Testing
@testable import ZettyCore

private let app = "/Applications/zetty.app/Contents/MacOS/zetty"

@Test func theLinkIsTheAppWhileTheServerIsOff() {
    #expect(CLILinkTarget.path(appExecutable: app, serverOn: false) == app)
}

/// zetty-rs hands every verb the app serves back to the app, so `zetty`
/// works as before and gains the server's own verbs and `--server`.
@Test func theLinkIsZettyRsWhileTheServerIsOn() {
    #expect(CLILinkTarget.path(appExecutable: app, serverOn: true)
        == "/Applications/zetty.app/Contents/Helpers/zetty-rs")
}
