import Foundation
import Testing
@testable import ZettyCore

/// The app asks zettyd how the machine's device stands: often while it
/// comes up or waits for a sign-in, rarely once it runs.
@Test func aRunningDeviceIsAskedEveryTenSeconds() {
    #expect(TailnetPoll.interval(for: .running(TailscaleStatus(backend: .running, me: nil, peers: []))) == 10)
}

@Test func anythingElseIsAskedEveryTwoSeconds() {
    for state: TailnetState in [.off, .starting, .needsLogin(nil), .needsApproval, .failed("x")] {
        #expect(TailnetPoll.interval(for: state) == 2, "\(state)")
    }
}

/// A caller zettyd hands over while this Mac isn't sharing hears why.
@Test func aMacNotSharingRefusesWithItsName() {
    #expect(RemoteServing.refusal(serving: false, machine: "Mini") == "Mini isn't sharing its projects")
    #expect(RemoteServing.refusal(serving: true, machine: "Mini") == nil)
}

/// The caller's node as zettyd's WhoIs found it (zetty-model's `Node`).
@Test func aCallersNodeIsRead() throws {
    let json = #"{"stable_id":"n2","host_name":"zetty-two","dns_name":"two.example.","os":"macOS","user_id":7,"tags":[],"addresses":["192.0.2.11"],"online":true}"#
    let node = try #require(TailscaleNode.parseServer(Data(json.utf8)))
    #expect(node.stableID == "n2")
    #expect(node.hostName == "zetty-two")
    #expect(node.dnsName == "two.example")
    #expect(node.userID == 7)
    #expect(TailscaleNode.parseServer(Data("{}".utf8)) == nil)
}
