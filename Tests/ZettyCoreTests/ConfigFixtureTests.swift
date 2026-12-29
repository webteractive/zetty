import Foundation
import Testing
@testable import ZettyCore

// The corpus `zetty-config` (Rust) is checked against: what this Swift code
// writes for each input in `Server/crates/zetty-config/tests/fixtures`.
// Written once with `ZETTY_WRITE_CONFIG_FIXTURES=1`, compared on every run
// after, so the Swift side stays the reference until it is deleted.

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

private func files(in dir: String, ending: String) -> [String] {
    let names = (try? FileManager.default.contentsOfDirectory(atPath: fixtures.appendingPathComponent(dir).path)) ?? []
    return names.filter { $0.hasSuffix(ending) }.sorted()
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

/// `<cases>.cases.jsonl` → `<name>.jsonl`: each case with its result. In
/// compare mode the results are recomputed from the pinned file's cases.
private func pinCases(_ cases: String, _ name: String, _ result: ([String: Any]) -> Any) {
    let source = writing ? jsonLines(cases) : jsonLines(name).compactMap { $0["case"] as? [String: Any] }
    #expect(!source.isEmpty, "no cases for \(name)")
    if writing {
        pin(source.map { line(["case": $0, "result": result($0)]) + "\n" }.joined(), name)
        return
    }
    for pinned in jsonLines(name) {
        guard let c = pinned["case"] as? [String: Any] else { continue }
        #expect(line(pinned["result"] ?? NSNull()) == line(result(c)), "\(name): \(c["name"] ?? c)")
    }
}

// MARK: - The config file

/// `AppDelegate`'s own directives, which come before the file's.
private let defaultDirectives = "shell-integration = zsh\nshell-integration-features = ssh-env,ssh-terminfo\n"

/// Every `.conf`, the starter file, and the divergent inputs through their
/// Swift equivalent (`.equiv`: what Swift reads the way the port reads the
/// `.conf`). A divergent input with no `.equiv` is pinned by hand.
private func eachConfig(_ body: (String, String) -> Void) {
    if writing { pin(AppConfig.defaultFileContents, "config/default.conf") }
    #expect(read("config/default.conf") == AppConfig.defaultFileContents)
    for name in files(in: "config", ending: ".conf") {
        body(read("config/" + name), "config/" + String(name.dropLast(5)))
    }
    for name in files(in: "config/divergent", ending: ".equiv") {
        body(read("config/divergent/" + name), "config/divergent/" + String(name.dropLast(6)))
    }
}

@Test func renderedMatchesTheFixtures() {
    eachConfig { text, base in pin(AppConfig.parse(text).rendered(), base + ".rendered") }
}

@Test func directivesMatchTheFixtures() {
    eachConfig { text, base in
        let config = AppConfig.parse(text)
        pin(defaultDirectives + config.ghostty.map { "\($0.key) = \($0.value)\n" }.joined(), base + ".ghostty")
    }
}

@Test func unsupportedKeysMatchTheFixtures() {
    eachConfig { text, base in
        pin(AppConfig.parse(text).unsupportedKeys.map { $0 + "\n" }.joined(), base + ".unsupported")
    }
}

// MARK: - Descriptors and the editors

private func describe<M>(_ d: SettingDescriptor<M>) -> [String: Any] {
    ["key": d.key, "kind": d.kind.name, "choices": d.kind.choices.map { $0 as Any } ?? NSNull(),
     "group": d.group, "applies": d.applies.rawValue, "default": object(d.defaultValue)]
}

@Test func descriptorsMatchTheFixture() {
    let all: [String: Any] = ["app": AppSettingKeys.descriptors.map(describe),
                              "project": ProjectSettingKeys.descriptors.map(describe)]
    pin(line(all) + "\n", "descriptors.json")
    let context: [String: Any] = [
        "darkSchemeNames": SettingContext.test.darkSchemeNames,
        "lightSchemeNames": SettingContext.test.lightSchemeNames,
        "paletteIDs": SettingContext.test.paletteIDs,
        "accounts": SettingContext.test.accounts.map { ["id": $0.id, "name": $0.name] },
        "symbols": ["star"].filter(SettingContext.test.symbolExists),
    ]
    pin(line(context) + "\n", "context.json")
}

private func appResult(_ c: [String: Any]) -> Any {
    let config = AppConfig.parse(c["file"] as? String ?? "")
    guard let command = decode(ConfigCommand.self, c["command"] ?? [:]) else { return "undecodable" }
    do {
        switch command.action {
        case .list, .get:
            let report = try AppConfigEditor.report(config, all: command.all, key: command.key)
            return ["report": object(report)]
        case .set, .unset:
            let r = try AppConfigEditor.apply(command, to: config, context: .test)
            return ["message": r.message, "rendered": r.config.rendered(), "ghosttyChanged": r.ghosttyChanged,
                    "unsupported": r.config.unsupportedKeys]
        }
    } catch {
        return ["refusal": error.message]
    }
}

private func actionName(_ action: ProjectAction?) -> Any {
    switch action {
    case nil: return NSNull()
    case .captureLayout: return "capture-layout"
    case .clearLayout: return "clear-layout"
    case .serverPanes(let on): return "server-panes:\(on)"
    case .serverProject(let on): return "server-project:\(on)"
    }
}

private func projectResult(_ c: [String: Any]) -> Any {
    guard let s = c["state"] as? [String: Any],
          let command = decode(ConfigCommand.self, c["command"] ?? [:]),
          let settings = decode(ProjectSettings.self, s["settings"] ?? [:]),
          let ref = decode(ConfigReport.ProjectRef.self, c["project"] ?? [:]) else { return "undecodable" }
    var state = ProjectConfigState(projectName: s["projectName"] as? String ?? "", settings: settings,
                                   layout: s["layout"] as? String ?? "", serverPanes: s["serverPanes"] as? Bool,
                                   serverProject: s["serverProject"] as? Bool,
                                   global: AppConfig.parse(s["global"] as? String ?? ""))
    state.serverSwitching = s["serverSwitching"] as? Bool ?? false
    do {
        switch command.action {
        case .list, .get:
            let report = try ProjectConfigEditor.report(state, project: ref, all: command.all, key: command.key,
                                                        palette: c["palette"] as? [String] ?? [])
            return ["report": object(report)]
        case .set, .unset:
            let r = try ProjectConfigEditor.apply(command, to: state, context: .test)
            return ["settings": object(r.settings), "action": actionName(r.action), "message": r.message]
        }
    } catch {
        return ["refusal": error.message]
    }
}

@Test func editsMatchTheFixtures() {
    pinCases("edits.cases.jsonl", "edits.jsonl", appResult)
    pinCases("project-edits.cases.jsonl", "project-edits.jsonl", projectResult)
}

// MARK: - Trust, JSON files, env, paths, SSH hosts

private let fingerprintCases: [[[String]]] = [
    [],
    [[".", "npm run dev"]],
    [[".", "a"], ["sub", "b"]],
    [["", ""]],
    [["1:2", "3"]],
    [["1", "2:3"]],
    [["docs/日本", "echo ✓ && ls"]],
    [[".", "a\nb"], ["/abs/path", "tail -f log"]],
]

@Test func fingerprintsMatchTheFixture() {
    let source: [[[String]]] = writing ? fingerprintCases
        : ((try? JSONSerialization.jsonObject(with: Data(read("trust-fingerprints.json").utf8))) as? [[String: Any]] ?? [])
            .compactMap { $0["commands"] as? [[String]] }
    #expect(!source.isEmpty)
    let pinned = source.map { commands -> [String: Any] in
        let list = commands.map { TemplateCommand(workingDir: $0[0], command: $0[1]) }
        return ["commands": commands, "fingerprint": StartupCommandTrust.fingerprint(list)]
    }
    pin(line(pinned) + "\n", "trust-fingerprints.json")
}

private func encodeLikeTheStores<T: Encodable>(_ value: T) -> String {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
    return (try? encoder.encode(value)).map { String(decoding: $0, as: UTF8.self) } ?? ""
}

@Test func jsonFilesAreWhatTheEncoderWrites() {
    let inputs = files(in: "json", ending: ".input.json")
    #expect(inputs.count >= 5)
    for name in inputs {
        let data = Data(read("json/" + name).utf8)
        let base = String(name.dropLast(".input.json".count))
        let written: String?
        switch base {
        case "project-settings", "empty-settings":
            written = (try? JSONDecoder().decode(ProjectSettingsFile.self, from: data)).map(encodeLikeTheStores)
        case "project-file":
            written = (try? JSONDecoder().decode(ProjectFile.self, from: data)).map(encodeLikeTheStores)
        case "layout-template":
            written = (try? JSONDecoder().decode(LayoutTemplate.self, from: data)).map(encodeLikeTheStores)
        case "trust":
            written = (try? JSONDecoder().decode(StartupCommandTrust.self, from: data)).map(encodeLikeTheStores)
        default:
            written = nil
        }
        #expect(written != nil, "\(name) did not decode")
        pin(written ?? "", "json/\(base).json")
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
    let cases = source.map { ["input": $0, "key": unplaced(ProjectSettingsStore.canonicalKey(placed($0)))] }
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

/// The rendered reports: from the editors, so they are real ones.
private func renderCases() -> [[String: Any]] {
    let every = AppConfig.parse(read("config/every-key.conf"))
    let state = ProjectConfigState(projectName: "my web", settings: ProjectSettings(color: "sky", env: ["A": "1"]),
                                   layout: "None", serverPanes: false, serverProject: false, global: AppConfig())
    let ref = ConfigReport.ProjectRef(id: "1a2b3c4d", name: "my web")
    var reports: [(ConfigReport, String)] = []
    if let r = try? AppConfigEditor.report(every, all: false, key: nil) { reports.append((r, "list")) }
    if let r = try? AppConfigEditor.report(AppConfig(), all: false, key: nil) { reports.append((r, "list")) }
    if let r = try? AppConfigEditor.report(every, all: false, key: "hibernate-after") { reports.append((r, "get")) }
    if let r = try? ProjectConfigEditor.report(state, project: ref, all: true, key: nil) { reports.append((r, "list")) }
    if let r = try? ProjectConfigEditor.report(ProjectConfigState(projectName: "web", settings: ProjectSettings(),
                                                                  layout: "None", serverPanes: nil,
                                                                  serverProject: nil, global: AppConfig()),
                                               project: ConfigReport.ProjectRef(id: "1a2b", name: "web"),
                                               all: false, key: nil) {
        reports.append((r, "list"))
    }
    return reports.flatMap { report, action in
        [false, true].map { ["render": ["report": object(report), "json": $0, "action": action]] }
    }
}

@Test func configCLIMatchesTheFixture() {
    if writing {
        let cases = jsonLines("config-cli.cases.jsonl") + renderCases()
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
