import Foundation
import Testing
@testable import ZettyCore

private func parsed(_ args: [String]) -> ConfigCommand? { try? ControlCLI.parseConfig(args).get() }

private func usage(_ args: [String]) -> String? {
    if case .failure(let refusal) = ControlCLI.parseConfig(args) { return refusal.message }
    return nil
}

private let report = ConfigReport(scope: "app", settings: [
    ConfigReport.Entry(key: "appearance", value: .string("dark"), effective: .string("dark"),
                       default: .string("system"), isDefault: false, kind: "choice",
                       choices: ["system", "dark", "light"], group: "General", applies: .now),
    ConfigReport.Entry(key: "zetty-server", value: .bool(false), effective: .bool(false),
                       default: .bool(false), isDefault: true, kind: "bool", choices: nil,
                       group: "Sessions", applies: .now),
])

@Test func flagsAfterTheKeyBelongToTheValue() {
    #expect(parsed(["set", "--project", "web", "agent.claude", "claude", "--resume"])
        == ConfigCommand(action: .set, key: "agent.claude", value: "claude --resume", project: "web"))
}

@Test func setTakesAddBeforeTheKey() {
    #expect(parsed(["set", "--add", "ghostty.keybind", "a=b"])
        == ConfigCommand(action: .set, key: "ghostty.keybind", value: "a=b", add: true))
}

@Test func setWithoutAValueIsUsage() {
    #expect(usage(["set", "zetty-server"])?.contains("zetty config unset") == true)
}

@Test func getAndUnsetTakeOneKey() {
    #expect(parsed(["get", "--project", "web", "color"]) == ConfigCommand(action: .get, key: "color", project: "web"))
    #expect(parsed(["unset", "zetty-server"]) == ConfigCommand(action: .unset, key: "zetty-server"))
    #expect(usage(["unset", "a", "b"]) != nil)
    #expect(usage(["get"]) != nil)
}

@Test func listTakesOptionsAnywhere() {
    #expect(parsed(["list", "--json", "--all", "--project", "web"])
        == ConfigCommand(action: .list, all: true, project: "web"))
    #expect(usage(["list", "zetty-server"]) != nil)
}

@Test func unknownSubVerbIsUsage() {
    #expect(usage(["frob"])?.contains("list, get, set, unset") == true)
    #expect(usage([])?.contains("list, get, set, unset") == true)
}

@Test func configRoundTripsOnTheWire() throws {
    let command = ConfigCommand(action: .set, key: "k", value: "v", add: true, project: "p")
    let request = try JSONDecoder().decode(ControlRequest.self,
                                           from: JSONEncoder().encode(ControlRequest.config(command)))
    #expect(request == .config(command))
    let response = try JSONDecoder().decode(ControlResponse.self,
                                            from: JSONEncoder().encode(ControlResponse.config(report)))
    #expect(response == .config(report))
}

@Test func humanListIsGroupedAndPointsAtJSON() {
    let text = ControlCLI.renderConfig(report, json: false)
    let lines = text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
    #expect(lines.contains("General"))
    #expect(lines.contains("Sessions"))
    #expect(lines.contains { $0.contains("appearance") && $0.contains("dark") && !$0.contains("(default)") })
    #expect(lines.contains { $0.contains("zetty-server") && $0.hasSuffix("false  (default)") })
    #expect(lines.last == "For agents and scripts: zetty config list --json")
}

@Test func humanListAlignsValues() {
    let rows = ControlCLI.renderConfig(report, json: false).split(separator: "\n").map(String.init)
    func column(_ key: String, _ value: String) -> Int? {
        guard let row = rows.first(where: { $0.contains(key) }), let r = row.range(of: value) else { return nil }
        return row.distance(from: row.startIndex, to: r.lowerBound)
    }
    #expect(column("appearance", "dark") != nil)
    #expect(column("appearance", "dark") == column("zetty-server", "false"))
}

@Test func jsonListIsTheReport() throws {
    let text = ControlCLI.renderConfig(report, json: true)
    #expect(try JSONDecoder().decode(ConfigReport.self, from: Data(text.utf8)) == report)
}

@Test func emptyListSaysWhatToDo() {
    let text = ControlCLI.renderConfig(ConfigReport(scope: "app", settings: []), json: false)
    #expect(text == "Every setting is at its default. See them all: zetty config list --all")
}

@Test func projectListNamesTheProject() {
    let r = ConfigReport(scope: "project", project: .init(id: "1a2b3c4d", name: "web"), settings: [])
    #expect(ControlCLI.renderConfig(r, json: false).contains("web"))
}

@Test func remoteRunRefusesConfig() {
    #expect(RemoteRunPolicy.refusal(.config(ConfigCommand(action: .list)), machine: "m")
        == "config stays on each Mac; run it on m itself")
    #expect(RemoteRunPolicy.refusal(.config(ConfigCommand(action: .get, key: "env.X", project: "p")), machine: "m") != nil)
}

// MARK: - Final review

/// `-h` after the key is part of the value, as every other flag is.
@Test func helpFlagsAfterTheKeyBelongToTheValue() {
    #expect(ControlCLI.asksForHelp("config", ["set", "agent.claude", "claude", "-h"]) == false)
    #expect(ControlCLI.asksForHelp("config", ["--help"]) == true)
    #expect(ControlCLI.asksForHelp("config", ["set", "--project", "web", "-h"]) == true)
}

/// Several words after the key are joined; one the shell kept together
/// (it held a space) is quoted, so a command line survives.
@Test func aQuotedWordInTheValueStaysQuoted() {
    #expect(parsed(["set", "--project", "web", "agent.claude", "claude", "--append-system-prompt", "be brief"])?.value
        == "claude --append-system-prompt 'be brief'")
    #expect(parsed(["set", "--project", "web", "name", "My Project"])?.value == "My Project")
}

@Test func getPointsAtItsOwnJSONForm() {
    let one = ConfigReport(scope: "app", settings: [report.settings[0]])
    #expect(ControlCLI.renderConfig(one, json: false, action: .get).contains("zetty config get --json appearance"))
    #expect(ControlCLI.renderConfig(report, json: false, action: .list).contains("zetty config list --json"))
}

/// A word the shell kept together stays one word when the stored command
/// line runs later: anything beyond plain characters is quoted, not only
/// spaces (`a;b` would otherwise run `b`).
@Test func aWordWithShellCharactersStaysQuoted() {
    for word in ["a;b", "$(id)", "`id`", "a|b", "a&b", "it's", "a\tb", "*", "~/x", "a>b", "#x", "!x"] {
        let value = parsed(["set", "--project", "web", "agent.claude", "claude", "--flag", word])?.value
        #expect(value == "claude --flag " + "'" + word.replacingOccurrences(of: "'", with: "'\\''") + "'",
                "\(word)")
    }
    #expect(parsed(["set", "--project", "web", "agent.claude", "claude", "--model=opus-4", "a/b.c,d@e%f+g:h"])?.value
        == "claude --model=opus-4 a/b.c,d@e%f+g:h")
}
