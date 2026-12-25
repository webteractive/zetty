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

/// One device for the app and the server: wanted (zettyd running, the app
/// polling it and offering its sign-in) while any of the three is on, so a
/// server-only Mac can sign in too.
@Test func theDeviceIsWantedWhileAnyOfTheThreeIsOn() {
    #expect(!RemoteServing.deviceWanted(server: false, serve: false, showMachines: false))
    #expect(RemoteServing.deviceWanted(server: true, serve: false, showMachines: false))
    #expect(RemoteServing.deviceWanted(server: false, serve: true, showMachines: false))
    #expect(RemoteServing.deviceWanted(server: false, serve: false, showMachines: true))
}

/// With the device down (zettyd not running, signed out, failed), `zetty
/// remote list` says why first, instead of listing every Mac as offline.
@Test func remoteListSaysWhyTheDeviceIsDown() {
    let report = RemoteMachinesReport(listing: true, serving: false, port: 47391, machines: [],
                                      problem: "Zetty's server isn't running")
    let lines = ControlCLI.remoteLines(report)
    #expect(lines.first == "Tailscale: Zetty's server isn't running")
    let decoded = try? JSONDecoder().decode(RemoteMachinesReport.self, from: JSONEncoder().encode(report))
    #expect(decoded?.problem == "Zetty's server isn't running")
}

@Test func theDeviceProblemIsWhatTheStateSays() {
    #expect(RemoteServing.problem(.failed("Zetty's server isn't running")) == "Zetty's server isn't running")
    #expect(RemoteServing.problem(.needsLogin(nil)) == "not signed in (Settings → Remote → Sign In…, or zetty remote sign-in)")
    #expect(RemoteServing.problem(.needsApproval) == "waiting for your tailnet's admin to approve this Mac")
    #expect(RemoteServing.problem(.starting) == nil)
    #expect(RemoteServing.problem(.off) == nil)
}

/// A caller zettyd hands over before this Mac's server is up (the app just
/// launched) hears it is starting, not that the Mac isn't sharing.
@Test func aCallerBeforeTheServerIsUpHearsItIsStarting() {
    #expect(RemoteServing.callerRefusal(sharing: false, machine: "mini") == "mini isn't sharing its projects")
    #expect(RemoteServing.callerRefusal(sharing: true, machine: "mini")
        == "Zetty on mini is still starting: try again in a moment")
}

/// The device's name is sent until zettyd has taken it: a first launch or
/// an upgrade finds zettyd not up yet, and the name must still arrive.
@Test func theNameIsSentUntilZettydHasIt() {
    #expect(TailnetPoll.nameToSend(wanted: "zetty-desk", taken: nil) == "zetty-desk")
    #expect(TailnetPoll.nameToSend(wanted: "zetty-desk", taken: "zetty-old") == "zetty-desk")
    #expect(TailnetPoll.nameToSend(wanted: "zetty-desk", taken: "zetty-desk") == nil)
    #expect(TailnetPoll.nameToSend(wanted: nil, taken: nil) == nil)
}
