import Foundation
import Testing
@testable import ZettyCore

private func key(_ name: String) -> SettingDescriptor<AppConfig> {
    guard let d = AppSettingKeys.descriptor(name) else { fatalError("no descriptor for \(name)") }
    return d
}

private func written(_ name: String, _ raw: String, to config: AppConfig = AppConfig()) throws -> AppConfig {
    var c = config
    try key(name).write(&c, raw, .test)
    return c
}

@Test func everyParsedKeyHasADescriptor() throws {
    let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    let source = try String(contentsOf: root.appendingPathComponent("Sources/ZettyCore/Config/AppConfig.swift"),
                            encoding: .utf8)
    let parseBody = source.components(separatedBy: "public static func parse(")[1]
        .components(separatedBy: "// MARK:")[0]
    let keys = parseBody.matches(of: /case "([a-z-]+)"/).map { String($0.1) }
    #expect(keys.count >= 36)
    for name in keys { #expect(AppSettingKeys.descriptor(name) != nil, "no descriptor for \(name)") }
}

@Test func boolTypoIsRefused() {
    var c = AppConfig()
    #expect(throws: SettingRefusal.self) { try key("zetty-server").write(&c, "ture", .test) }
    #expect(c == AppConfig())
}

@Test func boolAcceptsOnOffYesNo() throws {
    #expect(key("zetty-server").read(try written("zetty-server", "on")) == .bool(true))
    #expect(key("check-updates").read(try written("check-updates", "NO")) == .bool(false))
}

@Test func choiceRefusalNamesTheChoices() {
    var c = AppConfig()
    do {
        try key("appearance").write(&c, "blue", .test)
        Issue.record("blue was accepted")
    } catch {
        #expect(error.message.contains("system, dark, light"))
    }
}

@Test func schemeMustBeKnown() throws {
    var c = AppConfig()
    #expect(throws: SettingRefusal.self) { try key("theme-dark").write(&c, "Nope", .test) }
    #expect(key("theme-dark").read(try written("theme-dark", "zetty dark")) == .string("Zetty Dark"))
}

@Test func eachThemeTakesOnlyItsOwnAxis() {
    var c = AppConfig()
    #expect(throws: SettingRefusal.self) { try key("theme-dark").write(&c, "Zetty Light", .test) }
    #expect(throws: SettingRefusal.self) { try key("theme-light").write(&c, "Zetty Dark", .test) }
}

@Test func durationParses() throws {
    #expect(key("hibernate-after").read(try written("hibernate-after", "15m")) == .number(900))
    var c = AppConfig()
    #expect(throws: SettingRefusal.self) { try key("hibernate-after").write(&c, "soon", .test) }
}

@Test func sshHostsRefuseAnUnusableEntry() throws {
    var c = AppConfig()
    do {
        try key("zetty-server-ssh-hosts").write(&c, "a, -oProxyCommand=x", .test)
        Issue.record("an option-like host was accepted")
    } catch {
        #expect(error.message.contains("-oProxyCommand=x"))
    }
    #expect(key("zetty-server-ssh-hosts").read(try written("zetty-server-ssh-hosts", "a, me@b")) == .list(["a", "me@b"]))
}

@Test func homePathDefaultClears() throws {
    let set = try written("zetty-home-path", "~/work")
    #expect(key("zetty-home-path").read(try written("zetty-home-path", "default", to: set)) == .null)
}

@Test func resetRestoresTheDefault() throws {
    var c = try written("zetty-server", "true")
    key("zetty-server").reset(&c)
    #expect(key("zetty-server").read(c) == key("zetty-server").defaultValue)
}

@Test func valuesDisplayPlainly() {
    #expect(SettingValue.number(900).display == "900")
    #expect(SettingValue.number(1.5).display == "1.5")
    #expect(SettingValue.list(["a", "b"]).display == "a, b")
    #expect(SettingValue.null.display == "-")
}
