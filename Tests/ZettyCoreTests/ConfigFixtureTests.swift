import Foundation
import Testing
@testable import ZettyCore

// The halves of the shared corpus (`Server/crates/zetty-config/tests/fixtures`)
// whose Swift code is still in use: env pairs, project keys, SSH hosts and
// `zetty config`'s arguments and reports. `zetty-config` (Rust) checks the
// same files. Written with `ZETTY_WRITE_CONFIG_FIXTURES=1`, compared on
// every run after. The parser, editor and file halves went with the Swift
// code they pinned; the Rust tests still read those fixtures.

private let fixtures = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    .appendingPathComponent("Server/crates/zetty-config/tests/fixtures")
private let writing = ProcessInfo.processInfo.environment["ZETTY_WRITE_CONFIG_FIXTURES"] == "1"

/// Writes `actual` as the fixture `name`, or checks it equals the one there.
private func pin(_ actual: String, _ name: String) {
    let url = fixtures.appendingPathComponent(name)
    if writing {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                                 withIntermediateDirectories: true)
        #expect((try? actual.write(to: url, atomically: true, encoding: .utf8)) != nil, "\(name) not written")
        return
    }
    let expected = try? String(contentsOf: url, encoding: .utf8)
    #expect(expected != nil, "no fixture \(name)")
    #expect(expected == actual, "\(name)")
}

private func read(_ name: String) -> String {
    (try? String(contentsOf: fixtures.appendingPathComponent(name), encoding: .utf8)) ?? ""
}

/// One compact, key-sorted JSON line.
private func line(_ object: Any) -> String {
    let data = (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .fragmentsAllowed])) ?? Data()
    return String(decoding: data, as: UTF8.self)
}

private func object<T: Encodable>(_ value: T) -> Any {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys]
    guard let data = try? encoder.encode(value),
          let any = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else { return NSNull() }
    return any
}

private func decode<T: Decodable>(_ type: T.Type, _ any: Any) -> T? {
    guard let data = try? JSONSerialization.data(withJSONObject: any, options: [.fragmentsAllowed]) else { return nil }
    return try? JSONDecoder().decode(type, from: data)
}

private func jsonLines(_ name: String) -> [[String: Any]] {
    read(name).split(separator: "\n").compactMap {
        try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any]
    }
}

private let envCases: [[String]] = [
    ["A", "1"], ["", "x"], ["A", ""], ["A", " "], [" ", "x"], ["A=B", "x"], ["A", "x=y"], ["A", "line\nbreak"],
    ["A", "tab\tin"], ["A", "del\u{7F}"], ["ÜMLAUT", "ok"], ["A", "\u{85}"], ["A", "\u{3000}"], ["A", "\u{2028}"],
    ["A", " padded "], ["A\u{1}", "x"], ["A", "é"],
]

@Test func envPairsMatchTheFixture() {
    let source: [[String]] = writing ? envCases
        : ((try? JSONSerialization.jsonObject(with: Data(read("env-pairs.json").utf8))) as? [[String: Any]] ?? [])
            .compactMap { $0["pair"] as? [String] }
    #expect(!source.isEmpty)
    let pinned = source.map { ["pair": $0, "valid": EnvDirective.isValid(key: $0[0], value: $0[1])] as [String: Any] }
    pin(line(pinned) + "\n", "env-pairs.json")
}

private let canonicalInputs = [
    "<tmp>/real", "<tmp>/real/", "<tmp>/link", "<tmp>/link/sub", "<tmp>/real/../real/sub", "<tmp>/real/./sub",
    "<tmp>/missing/../real", "<tmp>/missing/x", "<tmp>//real", "<private-tmp>/real", "<tmp>/link/../real",
    "@home", "/", "/tmp", "/private/tmp/../tmp", "<home>", "<home>/zetty-no-such-dir/x",
]

@Test func canonicalKeysMatchTheFixture() throws {
    let made = FileManager.default.temporaryDirectory.appendingPathComponent("zcfg-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: made) }
    try FileManager.default.createDirectory(at: made.appendingPathComponent("real/sub"),
                                            withIntermediateDirectories: true)
    try FileManager.default.createSymbolicLink(atPath: made.appendingPathComponent("link").path,
                                               withDestinationPath: made.appendingPathComponent("real").path)
    let tmp = made.path
    let privateTmp = tmp.hasPrefix("/var/") ? "/private" + tmp : tmp
    let home = NSHomeDirectory()
    func placed(_ s: String) -> String {
        s.replacingOccurrences(of: "<private-tmp>", with: privateTmp)
            .replacingOccurrences(of: "<tmp>", with: tmp).replacingOccurrences(of: "<home>", with: home)
    }
    func unplaced(_ s: String) -> String {
        s.replacingOccurrences(of: privateTmp, with: "<private-tmp>")
            .replacingOccurrences(of: tmp, with: "<tmp>").replacingOccurrences(of: home, with: "<home>")
    }
    let source: [String] = writing ? canonicalInputs
        : ((try? JSONSerialization.jsonObject(with: Data(read("canonical-keys.json").utf8))) as? [String: Any])
            .flatMap { $0["cases"] as? [[String: Any]] }?.compactMap { $0["input"] as? String } ?? []
    #expect(!source.isEmpty)
    let cases = source.map { ["input": $0, "key": unplaced(CanonicalPath.canonicalKey(placed($0)))] }
    let pinned: [String: Any] = [
        "setup": ["dir real/sub", "link link -> <tmp>/real"],
        "cases": cases,
    ]
    pin(line(pinned) + "\n", "canonical-keys.json")
}

private let sshCases = [
    "box", "me@beam", "ok_host-1.lan", "-oProxyCommand=x", ".hidden", "@me", "bad host", "ünï", "", "a;b",
    "a$(x)", "_x", "9", "a/b", String(repeating: "a", count: 255), String(repeating: "a", count: 256),
]

@Test func sshHostsMatchTheFixture() {
    let source: [String] = writing ? sshCases
        : ((try? JSONSerialization.jsonObject(with: Data(read("ssh-hosts.json").utf8))) as? [String: Any])
            .flatMap { $0["hosts"] as? [[String: Any]] }?.compactMap { $0["host"] as? String } ?? []
    #expect(!source.isEmpty)
    let lists = [[" box ", "box", "-x", "me@beam", " ", "ünï", "me@beam"], []]
    let pinned: [String: Any] = [
        "hosts": source.map { ["host": $0, "valid": SSHServerHost.isValid($0)] },
        "lists": lists.map { ["hosts": $0, "usable": SSHServerHost.usable($0)] },
    ]
    pin(line(pinned) + "\n", "ssh-hosts.json")
}

// MARK: - `zetty config`'s arguments and reports

private func cliResult(_ c: [String: Any]) -> Any {
    if let args = c["args"] as? [String] {
        switch ControlCLI.parseConfig(args) {
        case .success(let command): return ["command": object(command)]
        case .failure(let refusal): return ["usage": refusal.message]
        }
    }
    guard let render = c["render"] as? [String: Any],
          let report = decode(ConfigReport.self, render["report"] ?? [:]),
          let action = ConfigCommand.Action(rawValue: render["action"] as? String ?? "") else { return "undecodable" }
    return ["text": ControlCLI.renderConfig(report, json: render["json"] as? Bool ?? false, action: action)]
}

@Test func configCLIMatchesTheFixture() {
    if writing {
        // The report cases were rendered from the Swift editors, now gone:
        // a rewrite keeps the pinned ones.
        let reports = jsonLines("config-cli.jsonl").compactMap { $0["case"] as? [String: Any] }
            .filter { $0["render"] != nil }
        let cases = jsonLines("config-cli.cases.jsonl") + reports
        pin(cases.map { line(["case": $0, "result": cliResult($0)]) + "\n" }.joined(), "config-cli.jsonl")
        return
    }
    let pinned = jsonLines("config-cli.jsonl")
    #expect(pinned.count > 20)
    for entry in pinned {
        guard let c = entry["case"] as? [String: Any] else { continue }
        #expect(line(entry["result"] ?? NSNull()) == line(cliResult(c)), "config-cli: \(c)")
    }
}
