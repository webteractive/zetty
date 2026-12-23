import Foundation
@testable import ZettyCore

extension SettingContext {
    /// A made-up context: two schemes, two palette ids, one account, one symbol.
    static let test = SettingContext(
        darkSchemeNames: ["Zetty Dark"],
        lightSchemeNames: ["Zetty Light"],
        paletteIDs: ["sky", "rose"],
        accounts: [SettingContext.Account(id: "a1", name: "work")],
        symbolExists: { $0 == "star" }
    )
}
