import Testing
@testable import ZettyCore

@Test func aServerWithNoNodeOffersSignIn() {
    #expect(ServerTailnetLine.text(state: "Off", name: nil, address: nil, authURL: nil) == "Not signed in")
    #expect(ServerTailnetLine.button(state: "Off") == .signIn)
}

/// The page is open in the browser; the button opens it again.
@Test func aPendingSignInSaysSoAndCanReopen() {
    #expect(ServerTailnetLine.text(state: "NeedsLogin", name: nil, address: nil, authURL: "https://login.example/a")
        == "Waiting for you to sign in, in your browser")
    #expect(ServerTailnetLine.button(state: "NeedsLogin") == .signIn)
}

@Test func aSignedInDeviceIsNamedWithItsAddress() {
    #expect(ServerTailnetLine.text(state: "Running", name: "zetty-mini-server", address: "192.0.2.16", authURL: nil)
        == "On Tailscale as zetty-mini-server (192.0.2.16)")
    #expect(ServerTailnetLine.text(state: "Running", name: nil, address: nil, authURL: nil) == "On Tailscale")
    #expect(ServerTailnetLine.button(state: "Running") == .signOut)
}

@Test func aServerThatIsNotRunningOffersNothing() {
    #expect(ServerTailnetLine.text(state: nil, name: nil, address: nil, authURL: nil) == "The server is not running")
    #expect(ServerTailnetLine.button(state: nil) == nil)
    #expect(ServerTailnetLine.text(state: "Starting", name: nil, address: nil, authURL: nil) == "Starting…")
    #expect(ServerTailnetLine.button(state: "Starting") == nil)
}

/// After Sign Out (and every restart after one) Tailscale says NeedsLogin
/// with no page: that is signed out, not a sign-in under way.
@Test func aSignedOutNodeSaysSo() {
    #expect(ServerTailnetLine.text(state: "NeedsLogin", name: nil, address: nil, authURL: nil) == "Not signed in")
    #expect(ServerTailnetLine.button(state: "NeedsLogin") == .signIn)
}

/// A start that failed (an unreadable saved sign-in) leaves the node off
/// with the reason. Signing in again would trip on the same sign-in, so the
/// row offers Sign Out, which forgets it; the view adds the reason.
@Test func aNodeThatFailedToStartOffersSignOut() {
    let why = "the saved sign-in could not be read"
    #expect(ServerTailnetLine.text(state: "Off", name: nil, address: nil, authURL: nil, problem: why)
        == "Could not start")
    #expect(ServerTailnetLine.button(state: "Off", problem: why) == .signOut)
    // No reason: plainly signed out.
    #expect(ServerTailnetLine.button(state: "Off", problem: nil) == .signIn)
    #expect(ServerTailnetLine.button(state: "Off", problem: "") == .signIn)
}

/// Waiting for the tailnet's admin: signing in again changes nothing, so
/// it offers Sign Out (to give up), as the app's own device row does.
@Test func aDeviceAwaitingApprovalOffersSignOut() {
    #expect(ServerTailnetLine.button(state: "NeedsMachineAuth") == .signOut)
}

/// A failed Sign In… or Sign Out stays on the line through the polls that
/// follow, until the device is on Tailscale after all.
@Test func aFailureStaysUntilTheDeviceIsOn() {
    let failed = "Could not sign in: timed out"
    #expect(ServerTailnetLine.text(state: "NeedsLogin", name: nil, address: nil, authURL: nil,
                                   failure: failed) == failed)
    #expect(ServerTailnetLine.text(state: nil, name: nil, address: nil, authURL: nil, failure: failed) == failed)
    #expect(ServerTailnetLine.text(state: "Running", name: "zetty-mac-server", address: nil, authURL: nil,
                                   failure: failed) == "On Tailscale as zetty-mac-server")
}

/// Sign In… that brings back no page says why nothing opened.
@Test func aSignInWithoutAPageSaysSo() {
    #expect(ServerTailnetLine.signInWithoutPage(state: "NeedsLogin") != nil)
    #expect(ServerTailnetLine.signInWithoutPage(state: "Starting") != nil)
    #expect(ServerTailnetLine.signInWithoutPage(state: "Running") == nil, "already on")
    #expect(ServerTailnetLine.signInWithoutPage(state: "NeedsMachineAuth") == nil, "the line says why")
}

/// A server waiting on a locked login Keychain starts by itself once it is
/// unlocked: the line says so, and offers no Sign Out, which would delete a
/// sign-in that is fine and make the next one a new device.
@Test func aLockedKeychainIsWaitedForWithNoSignOut() {
    #expect(ServerTailnetLine.text(state: "KeychainLocked", name: nil, address: nil, authURL: nil)
        == "Waiting for the login Keychain to be unlocked")
    #expect(ServerTailnetLine.button(state: "KeychainLocked") == nil)
}
