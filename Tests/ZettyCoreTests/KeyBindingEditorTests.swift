import Foundation
import Testing
@testable import ZettyCore

/// Settings' Keys editor: the prefix field and the bindings text become the
/// file's key lines, the lines that applied, with one message per line that
/// did not (`KeyBindingConfiguration.editing`).
struct KeyBindingEditorTests {
    private func chord(_ text: String) -> KeyChord { KeyChord.parse(text)!.normalized }

    @Test func thePrefixComesFirstThenTheBindLines() {
        let result = KeyBindingConfiguration.editing(
            prefix: "ctrl+a", lines: "bind = s split-vertical\ncopy-bind = n copy-cursor-down")
        #expect(result.issues.isEmpty)
        #expect(result.lines == [
            KeyLine(key: "prefix", value: "ctrl+a"),
            KeyLine(key: "bind", value: "s split-vertical"),
            KeyLine(key: "copy-bind", value: "n copy-cursor-down"),
        ])
    }

    @Test func aBlankPrefixWritesNoPrefixLine() {
        let result = KeyBindingConfiguration.editing(prefix: "  ", lines: "bind = s split-vertical")
        #expect(result.lines == [KeyLine(key: "bind", value: "s split-vertical")])
    }

    @Test func editingReplacesEveryLine() {
        let result = KeyBindingConfiguration.editing(prefix: "", lines: "copy-bind = n copy-cursor-down")
        let layer = KeyBindingConfiguration(lines: result.lines, passthrough: true)
        #expect(result.issues.isEmpty)
        #expect(layer.prefix == chord("ctrl+b"))
        #expect(layer.sourceLines == ["copy-bind = n copy-cursor-down"])
        #expect(layer.prefixTable == BindingCommand.defaultPrefixTable)
    }

    @Test func passthroughStaysWithTheFileNotTheLines() {
        let result = KeyBindingConfiguration.editing(prefix: "ctrl+a", lines: "")
        let layer = KeyBindingConfiguration(lines: result.lines, passthrough: false)
        #expect(layer.passPrefixToMultiplexer == false)
        #expect(layer.prefix == chord("ctrl+a"))
    }

    @Test func badLinesAreNamedAndCommentsSkipped() {
        let result = KeyBindingConfiguration.editing(prefix: "ctrl+", lines: """
        # a comment

        bind = s not-a-command
        prefix = ctrl+a
        font-size = 14
        """)
        #expect(result.issues.count == 4)
        #expect(result.lines.isEmpty)
    }

    /// The key check the app runs on a planned edit's key lines (the core
    /// hands a binding change to it): a bind it cannot build is refused,
    /// named; good lines pass.
    @Test func aBindWithIssuesFailsTheKeyCheck() {
        let bad = [KeyLine(key: "bind", value: "s not-a-command")]
        #expect(KeyBindingConfiguration.keyCheckIssue(bad, passthrough: true) != nil)
        let good = [KeyLine(key: "bind", value: "s split-vertical")]
        #expect(KeyBindingConfiguration.keyCheckIssue(good, passthrough: true) == nil)
    }

    @Test func theLinesBuildTheLayerTheEditorShowed() {
        let result = KeyBindingConfiguration.editing(prefix: "ctrl+a", lines: "bind = s split-vertical")
        var direct = KeyBindingConfiguration(passPrefixToMultiplexer: true)
        direct.applyPrefix("ctrl+a")
        direct.applyBind("s split-vertical", toCopyTable: false)
        #expect(KeyBindingConfiguration(lines: result.lines, passthrough: true) == direct)
    }
}
