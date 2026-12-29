import Foundation
import Testing
@testable import ZettyCore

@Test func toggleFileTreeHasAConfigName() {
    #expect(BindingCommand.toggleFileTree.configName == "toggle-file-tree")
}

@Test func toggleFileTreeParsesFromItsConfigName() {
    #expect(BindingCommand(configName: "toggle-file-tree") == .toggleFileTree)
}

@Test func prefixEIsBoundToToggleFileTreeByDefault() {
    let chord = KeyChord.parse("e")!.normalized
    #expect(BindingCommand.defaultPrefixTable[chord] == .toggleFileTree)
}

@Test func toggleFileTreeCanBeRebound() {
    var configuration = KeyBindingConfiguration()
    configuration.applyBind("f toggle-file-tree", toCopyTable: false)
    let chord = KeyChord.parse("f")!.normalized
    #expect(configuration.prefixTable[chord] == .toggleFileTree)
    #expect(configuration.issues.isEmpty)
}

/// An accepted `bind` line, as the core hands it back after a save, still
/// binds the file tree (the core's half: it keeps the line through a render).
@Test func reboundToggleSurvivesARenderRoundTrip() {
    let layer = KeyBindingConfiguration(lines: [KeyLine(key: "bind", value: "f toggle-file-tree")], passthrough: true)
    let chord = KeyChord.parse("f")!.normalized
    #expect(layer.prefixTable[chord] == .toggleFileTree)
}
