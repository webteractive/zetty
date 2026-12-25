import Testing
@testable import ZettyCore

/// The server's line shows this Mac's one Zetty device, the one Other
/// Macs signs in: it never offers a sign-in of its own, and says where to.
@Test func aSignedOutDevicePointsToOtherMacs() {
    for state in ["Off", "Stopped", "NeedsLogin"] {
        #expect(ServerTailnetLine.text(state: state, name: nil, address: nil, authURL: nil)
            == "Not signed in; sign in under Other Macs")
    }
}

@Test func aPendingSignInSaysSo() {
    #expect(ServerTailnetLine.text(state: "NeedsLogin", name: nil, address: nil, authURL: "https://login.example/a")
        == "Waiting for you to sign in, in your browser")
}

@Test func aSignedInDeviceIsNamedWithItsAddress() {
    #expect(ServerTailnetLine.text(state: "Running", name: "zetty-mini", address: "192.0.2.16", authURL: nil)
        == "On Tailscale as zetty-mini (192.0.2.16)")
    #expect(ServerTailnetLine.text(state: "Running", name: nil, address: nil, authURL: nil) == "On Tailscale")
}

@Test func aServerThatIsNotRunningSaysSo() {
    #expect(ServerTailnetLine.text(state: nil, name: nil, address: nil, authURL: nil) == "The server is not running")
    #expect(ServerTailnetLine.text(state: "Starting", name: nil, address: nil, authURL: nil) == "Starting…")
}

/// A start that failed (an unreadable saved sign-in) leaves the node off
/// with the reason; the view adds it after the line.
@Test func aNodeThatFailedToStartSaysSo() {
    #expect(ServerTailnetLine.text(state: "Off", name: nil, address: nil, authURL: nil,
                                   problem: "the saved sign-in could not be read") == "Could not start")
}

@Test func aDeviceAwaitingApprovalSaysSo() {
    #expect(ServerTailnetLine.text(state: "NeedsMachineAuth", name: nil, address: nil, authURL: nil)
        == "Waiting for your tailnet's admin to approve this device")
}

@Test func aLockedKeychainIsWaitedFor() {
    #expect(ServerTailnetLine.text(state: "KeychainLocked", name: nil, address: nil, authURL: nil)
        == "Waiting for the login Keychain to be unlocked")
}
