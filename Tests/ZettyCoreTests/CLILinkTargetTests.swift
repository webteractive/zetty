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

/// The link follows the setting when it is this build's, in either form,
/// and when it dangles at a Zetty that is gone (moved or deleted: the user
/// installed it, and only this copy can mend it). Anyone else's link, or
/// a Zetty still there, is left alone.
@Test func theLinkIsRepointedWhenItIsOursOrAMovedZettys() {
    let moved = "/Users/me/Downloads/zetty.app/Contents/MacOS/zetty"
    func follow(_ dest: String, serverOn: Bool = false, exists: Bool = true) -> Bool {
        CLILinkTarget.shouldRepoint(dest: dest, appExecutable: app, serverOn: serverOn, destExists: exists)
    }
    #expect(!follow(app))
    #expect(follow(app, serverOn: true))
    #expect(follow("/Applications/zetty.app/Contents/Helpers/zetty-rs"))
    #expect(follow(moved, exists: false))
    #expect(follow("/Users/me/Downloads/zetty.app/Contents/Helpers/zetty-rs", exists: false))
    #expect(!follow(moved), "another Zetty still there")
    #expect(!follow("/usr/local/bin/zetty-dev", exists: false), "not a Zetty app's")
}
