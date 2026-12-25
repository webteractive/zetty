import Foundation
import Testing
@testable import ZettyCore

private let status = TailscaleStatus(backend: .running, me: nil, peers: [])

private func state(_ s: String, url: String? = nil, error: String? = nil,
                   status: TailscaleStatus? = nil) -> TailnetState {
    ServerTailnetState.from(info: ServerTailnetSnapshot(state: s, authURL: url, error: error), status: status)
}

@Test func anUnreachableServerIsNotRunning() {
    #expect(ServerTailnetState.from(info: nil, status: nil) == .failed("Zetty's server isn't running"))
}

@Test func aRunningServerCarriesItsStatus() {
    #expect(state("Running", status: status) == .running(status))
}

/// Running, but the full status could not be read yet: still starting.
@Test func aRunningServerWithoutStatusIsStarting() {
    #expect(state("Running") == .starting)
}

@Test func aSignInWaitsWithItsURL() {
    #expect(state("NeedsLogin", url: "https://login.tailscale.com/a/x")
        == .needsLogin(URL(string: "https://login.tailscale.com/a/x")))
    #expect(state("NeedsLogin") == .needsLogin(nil))
}

@Test func anApprovalIsWaitedFor() {
    #expect(state("NeedsMachineAuth") == .needsApproval)
}

@Test func aLockedKeychainOrAStartIsStarting() {
    #expect(state("KeychainLocked") == .starting)
    #expect(state("Starting") == .starting)
}

@Test func anOffServerWithAnErrorFailed() {
    #expect(state("Off", error: "no network") == .failed("no network"))
}

/// zettyd starts no node until a Mac has a sign-in, so "Off" (with no
/// error) is a Mac to sign in: Sign In… must be offered, which starts it
/// (`TailnetLogin`). Before, it read as off and no sign-in was possible.
@Test func aServerWithNoSignInOffersOne() {
    #expect(state("Off") == .needsLogin(nil))
    #expect(state("Stopped") == .needsLogin(nil))
}

/// zettyd's GetTailnetStatus: zetty-model's Status, snake_case.
@Test func theServerStatusShapeParses() throws {
    let json = """
    {"backend":"Running","login_name":"me@example.com",
     "me":{"stable_id":"n1","host_name":"zetty-mini","dns_name":"zetty-mini.tailnet.example","os":"macOS",
           "user_id":7,"tags":[],"addresses":["192.0.2.10"],"online":true},
     "peers":[{"stable_id":"n2","host_name":"zetty-box","dns_name":"","os":"linux","user_id":7,
               "tags":["tag:zetty"],"addresses":["192.0.2.11"],"online":false}]}
    """
    let parsed = try #require(TailscaleStatus.parseServer(Data(json.utf8)))
    #expect(parsed.backend == .running)
    #expect(parsed.loginName == "me@example.com")
    #expect(parsed.me?.hostName == "zetty-mini")
    #expect(parsed.me?.dnsName == "zetty-mini.tailnet.example")
    #expect(parsed.peers.map(\.hostName) == ["zetty-box"])
    #expect(parsed.peers.first?.tags == ["tag:zetty"])
    #expect(parsed.peers.first?.online == false)
    #expect(TailscaleStatus.parseServer(Data("null".utf8)) == nil)
}

/// Only an https page on Tailscale's own site is ever opened, as for the
/// app's own node.
@Test func aSignInPageOffTailscaleIsDropped() {
    #expect(state("NeedsLogin", url: "file:///etc/passwd") == .needsLogin(nil))
    #expect(state("NeedsLogin", url: "https://evil.example/a") == .needsLogin(nil))
    #expect(state("NeedsLogin", url: "http://login.tailscale.com/a/x") == .needsLogin(nil))
}

/// zettyd's peers carry Tailscale's last sighting, as the sidebar's "seen …".
@Test func aPeersLastSightingIsRead() throws {
    let json = #"{"backend":"Running","me":null,"login_name":null,"peers":[{"stable_id":"n1","host_name":"zetty-box","dns_name":"","os":"macOS","user_id":7,"tags":[],"addresses":[],"online":false,"last_seen":"2026-12-26T01:02:03Z"}]}"#
    let status = try #require(TailscaleStatus.parseServer(Data(json.utf8)))
    #expect(status.peers.first?.lastSeen == ISO8601DateFormatter().date(from: "2026-12-26T01:02:03Z"))
}
