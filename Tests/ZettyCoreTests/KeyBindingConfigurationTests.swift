import Foundation
import Testing
@testable import ZettyCore

private func chord(_ text: String) -> KeyChord { KeyChord.parse(text)!.normalized }

/// The layer the core's key lines build: `text`'s `key = value` lines, as
/// the config core sends them (`key_lines`), in file order.
private func layer(_ text: String) -> KeyBindingConfiguration {
    KeyBindingConfiguration(lines: keyLines(text), passthrough: true)
}

private func keyLines(_ text: String) -> [KeyLine] {
    text.split(separator: "\n").compactMap { raw in
        let line = raw.trimmingCharacters(in: .whitespaces)
        guard !line.hasPrefix("#"), let eq = line.firstIndex(of: "=") else { return nil }
        let key = line[..<eq].trimmingCharacters(in: .whitespaces)
        guard ["prefix", "bind", "copy-bind"].contains(key) else { return nil }
        return KeyLine(key: key, value: line[line.index(after: eq)...].trimmingCharacters(in: .whitespaces))
    }
}

// MARK: - Defaults

@Test func keybindingsDefaultsWhenNoConfigLines() {
    let bindings = layer("")
    #expect(bindings.prefix == chord("ctrl+b"))
    #expect(bindings.prefixTable == BindingCommand.defaultPrefixTable)
    #expect(bindings.copyTable == BindingCommand.defaultCopyTable)
    #expect(bindings.issues.isEmpty)
}

// MARK: - prefix =

@Test func keybindingsCustomPrefixHonored() {
    let config = layer("prefix = ctrl+space")
    #expect(config.prefix == chord("ctrl+space"))
}

@Test func keybindingsInvalidPrefixKeepsDefaultAndReportsIssue() {
    let config = layer("prefix = ctrl+")
    #expect(config.prefix == chord("ctrl+b"))
    #expect(config.issues.count == 1)
}

// MARK: - bind =

@Test func keybindingsBindOverridesSingleChord() {
    let bindings = layer("bind = s split-vertical")
    #expect(bindings.prefixTable[chord("s")] == .splitVertical)
    // The rest of the defaults are untouched.
    #expect(bindings.prefixTable[chord("%")] == .splitVertical)
    #expect(bindings.prefixTable[chord("c")] == .newTab)
}

@Test func keybindingsRepeatedBindsAccumulateAndLastWinsPerChord() {
    let bindings = layer("""
    bind = s split-vertical
    bind = S split-horizontal
    bind = s close-pane
    """)
    #expect(bindings.prefixTable[chord("s")] == .closePane)
    #expect(bindings.prefixTable[chord("S")] == .splitHorizontal)
}

@Test func keybindingsBindSelectTab() {
    let config = layer("bind = t select-tab-4")
    #expect(config.prefixTable[chord("t")] == .selectTab(4))
}

// MARK: - copy-bind =

@Test func keybindingsCopyBindTargetsCopyTable() {
    let bindings = layer("copy-bind = n copy-cursor-down")
    #expect(bindings.copyTable[chord("n")] == .copyCursorDown)
    // Prefix table untouched by copy-bind.
    #expect(bindings.prefixTable[chord("n")] == .nextTab)
    // Copy defaults otherwise intact.
    #expect(bindings.copyTable[chord("j")] == .copyCursorDown)
}

// MARK: - Bad lines

@Test func keybindingsBadChordAndUnknownCommandAreSkippedWithIssues() {
    let bindings = layer("""
    bind = ctrl+ split-vertical
    bind = s explode-pane
    bind = s
    copy-bind = q copy-exit
    """)
    #expect(bindings.issues.count == 3)
    #expect(bindings.prefixTable[chord("s")] == nil)
    #expect(bindings.copyTable[chord("q")] == .copyExit)
}

// MARK: - Persist round-trip

@Test func keybindingsDefaultFileParsesCleanly() {
    // The starter file the core writes (pinned in the shared fixtures).
    let starter = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("Server/crates/zetty-config/tests/fixtures/config/default.conf")
    let text = try? String(contentsOf: starter, encoding: .utf8)
    #expect(text != nil)
    let config = layer(text ?? "")
    #expect(config.issues.isEmpty)
    #expect(config.prefix == chord("ctrl+b"))
}
