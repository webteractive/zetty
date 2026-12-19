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
