import Foundation
import Testing
@testable import ZettyCore

private func cmd(_ action: ConfigCommand.Action, _ key: String? = nil, _ value: String? = nil,
                 add: Bool = false, all: Bool = false) -> ConfigCommand {
    ConfigCommand(action: action, key: key, value: value, add: add, all: all, project: nil)
}

private func apply(_ c: ConfigCommand, to config: AppConfig = AppConfig()) throws(SettingRefusal)
    -> (config: AppConfig, message: String, ghosttyChanged: Bool) {
    try AppConfigEditor.apply(c, to: config, context: .test)
}

private func refusal(_ c: ConfigCommand, to config: AppConfig = AppConfig()) -> String? {
    do { _ = try apply(c, to: config); return nil } catch { return error.message }
}

private let keybinds = AppConfig.parse("keybind = a=b\nfont-size = 13\nkeybind = c=d\n")

@Test func setWritesAndSaysSo() throws {
    let r = try apply(cmd(.set, "zetty-server", "true"))
    #expect(r.config.serverEnabled)
    #expect(r.message == "zetty-server = true")
    #expect(!r.ghosttyChanged)
}

@Test func setToTheSameValueSaysAlready() throws {
    let r = try apply(cmd(.set, "zetty-server", "false"))
    #expect(r.message == "zetty-server is already false")
}

@Test func unknownBareKeyPointsAtGhostty() {
    #expect(refusal(cmd(.set, "font-size", "14"))?.contains("not a Zetty setting (Ghostty settings are ghostty.font-size)") == true)
}

@Test func ghosttySetReplacesEveryLine() throws {
    let r = try apply(cmd(.set, "ghostty.keybind", "x=y"), to: keybinds)
    #expect(r.config.ghostty.filter { $0.key == "keybind" }.map(\.value) == ["x=y"])
    #expect(r.config.ghostty.contains(GhosttyDirective(key: "font-size", value: "13")))
    #expect(r.ghosttyChanged)
}

@Test func ghosttyAddAppends() throws {
    let r = try apply(cmd(.set, "ghostty.keybind", "x=y", add: true), to: keybinds)
    #expect(r.config.ghostty.filter { $0.key == "keybind" }.map(\.value) == ["a=b", "c=d", "x=y"])
}

@Test func ghosttyUnsetRemovesThem() throws {
    let r = try apply(cmd(.unset, "ghostty.keybind"), to: keybinds)
    #expect(r.config.ghostty == [GhosttyDirective(key: "font-size", value: "13")])
    #expect(r.ghosttyChanged)
}

@Test func ghosttyKeyThatIsZettysIsRefused() {
    #expect(refusal(cmd(.set, "ghostty.zetty-server", "true")) != nil)
}

@Test func bindWithIssuesIsRefused() {
    let message = refusal(cmd(.set, "bind", "nonsense"))
    #expect(message?.contains("bind") == true)
}

@Test func bindAddKeepsTheOthers() throws {
    let first = try apply(cmd(.set, "bind", "x close-pane")).config
    let both = try apply(cmd(.set, "bind", "y split-vertical", add: true), to: first).config
    #expect(AppSettingKeys.bindingValues(both, "bind") == ["x close-pane", "y split-vertical"])
}

@Test func addOnASingleValueKeyIsRefused() {
    #expect(refusal(cmd(.set, "zetty-server", "true", add: true)) == "--add is for bind, copy-bind and ghostty.<key>")
}

@Test func reservedButUnsupportedKeyIsRefusedBySet() {
    #expect(refusal(cmd(.set, "zetty-not-a-key", "1"))?.contains("zetty-not-a-key") == true)
}

@Test func listShowsOnlyChangedUnlessAll() throws {
    #expect(try AppConfigEditor.report(AppConfig(), all: false, key: nil).settings.isEmpty)
    let changed = try apply(cmd(.set, "zetty-server", "true")).config
    #expect(try AppConfigEditor.report(changed, all: false, key: nil).settings.map(\.key) == ["zetty-server"])
    let everything = try AppConfigEditor.report(keybinds, all: true, key: nil).settings.map(\.key)
    #expect(everything.count == AppSettingKeys.descriptors.count + 2)
    #expect(everything.suffix(2) == ["ghostty.keybind", "ghostty.font-size"])
}

@Test func getUnknownKeyIsRefused() {
    #expect(throws: SettingRefusal.self) { try AppConfigEditor.report(AppConfig(), all: false, key: "nope") }
}

@Test func getGhosttyKeyListsItsLines() throws {
    let entry = try AppConfigEditor.report(keybinds, all: false, key: "ghostty.keybind").settings
    #expect(entry.map(\.value) == [.list(["a=b", "c=d"])])
}

@Test func effectiveEqualsValueAtAppScope() throws {
    let report = try AppConfigEditor.report(AppConfig(), all: true, key: nil)
    #expect(report.scope == "app")
    #expect(report.settings.allSatisfy { $0.effective == $0.value })
}

@Test func unsetPutsTheDefaultBack() throws {
    let on = try apply(cmd(.set, "zetty-server", "true")).config
    let r = try apply(cmd(.unset, "zetty-server"), to: on)
    #expect(!r.config.serverEnabled)
    #expect(r.message == "zetty-server = false (the default)")
}

@Test func commandDecodesWithoutAddOrAll() throws {
    let c = try JSONDecoder().decode(ConfigCommand.self, from: Data(#"{"action":"list"}"#.utf8))
    #expect(c == ConfigCommand(action: .list, key: nil, value: nil, add: false, all: false, project: nil))
}

// MARK: - Final review

/// A line break would write a second line, which the next load reads as a
/// key of its own (a Ghostty line libghostty may reject, dropping them all).
@Test func aLineBreakInAnyValueIsRefused() {
    for (key, value) in [("zetty-file-tree-ignore", "node_modules\nfont-size = banana"),
                         ("editor", "code\r\n--wait"),
                         ("ghostty.font-family", "Menlo\r\nfont-size = banana"),
                         ("bind", "x close-pane\u{2028}y split-vertical")] {
        #expect(refusal(cmd(.set, key, value)) == "\(key): a value is one line", "\(key)")
    }
}

/// The file's own forms: "2h", and "off" for none.
@Test func durationsTakeHoursAndOff() throws {
    #expect(try apply(cmd(.set, "hibernate-after", "2h")).config.hibernateAfter == 7200)
    let on = try apply(cmd(.set, "hibernate-after", "60m")).config
    #expect(try apply(cmd(.set, "hibernate-after", "off"), to: on).config.hibernateAfter == 0)
}

/// What the file would read back differently is refused, not saved as
/// something else (0.5 seconds is written "0", which is off).
@Test func aValueTheFileCannotHoldIsRefused() {
    #expect(refusal(cmd(.set, "hibernate-after", "0.5"))
        == "hibernate-after: \"0.5\" would be saved as 0")
    #expect(refusal(cmd(.set, "zetty-file-tree-width", "0.4"))
        == "zetty-file-tree-width: \"0.4\" would be saved as 220")
}

@Test func unsetRemovesARetiredKey() throws {
    let config = AppConfig.parse("zetty-retired-thing = 1\n")
    #expect(config.unsupportedKeys == ["zetty-retired-thing"])
    let r = try apply(cmd(.unset, "zetty-retired-thing"), to: config)
    #expect(r.config.unsupportedKeys.isEmpty)
    #expect(r.message == "zetty-retired-thing removed")
    #expect(refusal(cmd(.unset, "zetty-retired-thing")) == "zetty-retired-thing is not set")
}
