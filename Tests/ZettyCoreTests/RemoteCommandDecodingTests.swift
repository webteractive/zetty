import Foundation
import Testing
@testable import ZettyCore

/// The two Macs update on their own schedules. A serving Mac that doesn't
/// fully understand a command refuses it, naming what it doesn't know,
/// instead of running a different command than the one asked for.

@Test func samplesCoverEveryCase() {
    #expect(ControlRequestSamples.all.count == ControlRequestSamples.caseCount)
    #expect(Set(ControlRequestSamples.all.map(ControlRequestSamples.index(of:))) == Set(0..<ControlRequestSamples.caseCount))
}

@Test func strictDecodeAcceptsEveryRequestThisBuildSends() throws {
    for request in ControlRequestSamples.all {
        let json = String(decoding: try JSONEncoder().encode(request), as: UTF8.self)
        let result = RemoteCommandDecoding.decode(json, machine: "mini", zettyVersion: "0.1.65")
        #expect(result == .success(request), "\(json)")
    }
}

@Test func strictDecodeRefusesAnUnknownKey() {
    let json = #"{"command":"close","target":{"kind":"pane","value":"ab12cd34"},"wholeTab":false,"force":false,"dryRun":true}"#
    let result = RemoteCommandDecoding.decode(json, machine: "mini", zettyVersion: "0.1.64")
    #expect(result == .failure(RemoteRunRefusal(
        message: "mini's Zetty (0.1.64) doesn't understand `--dry-run` for `close`; update it")))
}

@Test func strictDecodeRefusesAnUnknownCommand() {
    let result = RemoteCommandDecoding.decode(#"{"command":"teleport"}"#, machine: "mini", zettyVersion: "0.1.64")
    #expect(result == .failure(RemoteRunRefusal(message: "mini's Zetty (0.1.64) doesn't know `teleport`; update it")))
}

@Test func strictDecodeRefusesAnUnknownWakeWord() {
    let json = #"{"command":"wake","project":"p","wake":"replay"}"#
    let result = RemoteCommandDecoding.decode(json, machine: "mini", zettyVersion: "0.1.64")
    #expect(result == .failure(RemoteRunRefusal(
        message: "mini's Zetty (0.1.64) doesn't understand `--fresh/--shell` for `wake`; update it")))
}

@Test func strictDecodeRefusesAnUnknownNestedKey() {
    let json = #"{"command":"focus","target":{"kind":"pane","value":"ab12cd34","exact":true}}"#
    let result = RemoteCommandDecoding.decode(json, machine: "mini", zettyVersion: "0.1.64")
    #expect(result == .failure(RemoteRunRefusal(
        message: "mini's Zetty (0.1.64) doesn't understand `--exact` for `focus`; update it")))
}

@Test func anOlderSendersMissingDefaultsAreFine() throws {
    let json = #"{"command":"close","target":{"kind":"pane","value":"ab12cd34"},"wholeTab":false}"#
    #expect(try RemoteCommandDecoding.decode(json, machine: "mini", zettyVersion: "0.1.65").get()
            == .close(target: .pane("ab12cd34"), wholeTab: false, force: false))
}

@Test func notJSONIsRefused() {
    #expect(RemoteCommandDecoding.decode("nope", machine: "mini", zettyVersion: "0.1.65")
            == .failure(RemoteRunRefusal(message: "mini couldn't read the command")))
}

/// A field a newer build added and left at its default (false, null,
/// empty) doesn't change the command, so an older Mac runs it; set, it
/// would, so it is refused. Without this, the first always-encoded flag
/// added to an existing verb would break that verb for every older Mac.
@Test func anUnknownKeyLeftUnsetIsFine() throws {
    let json = #"{"command":"close","target":{"kind":"pane","value":"ab12cd34"},"wholeTab":false,"force":false,"dryRun":false,"note":null,"tags":[],"label":""}"#
    #expect(try RemoteCommandDecoding.decode(json, machine: "mini", zettyVersion: "0.1.64").get()
            == .close(target: .pane("ab12cd34"), wholeTab: false, force: false))
    let zero = #"{"command":"close","target":{"kind":"pane","value":"ab12cd34"},"wholeTab":false,"retries":0}"#
    #expect(RemoteCommandDecoding.decode(zero, machine: "mini", zettyVersion: "0.1.64")
            == .failure(RemoteRunRefusal(message: "mini's Zetty (0.1.64) doesn't understand `--retries` for `close`; update it")))
}

/// A key whose flag is spelled differently is named by the flag a person
/// typed, not the wire name.
@Test func refusalsNameTheFlagNotTheWireKey() {
    let json = #"{"command":"close","target":{"kind":"pane","value":"ab12cd34"},"wholeTab":"yes"}"#
    #expect(RemoteCommandDecoding.decode(json, machine: "mini", zettyVersion: "0.1.64")
            == .failure(RemoteRunRefusal(message: "mini's Zetty (0.1.64) couldn't read `close`; update it")))
    #expect(RemoteCommandDecoding.flag(forKey: "wholeTab") == "--tab")
    #expect(RemoteCommandDecoding.flag(forKey: "killSessions") == "--kill-sessions")
    #expect(RemoteCommandDecoding.flag(forKey: "asker") == "--self")
    #expect(RemoteCommandDecoding.flag(forKey: "dryRun") == "--dry-run")
}

/// When the asking Mac is the older one, it is the one to update.
@Test func anOlderAskerIsToldToUpdateItself() {
    let json = #"{"command":"close","target":{"kind":"pane","value":"ab12cd34"},"wholeTab":false,"legacy":true}"#
    #expect(RemoteCommandDecoding.decode(json, machine: "mini", zettyVersion: "0.1.66", askerVersion: "0.1.64")
            == .failure(RemoteRunRefusal(message:
                "mini's Zetty (0.1.66) doesn't understand `--legacy` for `close`; update this Mac (it runs 0.1.64)")))
    #expect(RemoteCommandDecoding.decode(#"{"command":"gone"}"#, machine: "mini", zettyVersion: "0.1.66",
                                         askerVersion: "0.1.64")
            == .failure(RemoteRunRefusal(message: "mini's Zetty (0.1.66) doesn't know `gone`; update this Mac (it runs 0.1.64)")))
    #expect(RemoteCommandDecoding.decode(json, machine: "mini", zettyVersion: "0.1.64", askerVersion: "0.1.66")
            == .failure(RemoteRunRefusal(message: "mini's Zetty (0.1.64) doesn't understand `--legacy` for `close`; update it")))
    #expect(RemoteCommandDecoding.isOlder("0.1.9", than: "0.1.10"))
    #expect(!RemoteCommandDecoding.isOlder("0.1.10", than: "0.1.9"))
    #expect(!RemoteCommandDecoding.isOlder("dev", than: "0.1.10"))
}
