import Foundation

// MARK: - Typed settings for `zetty config`
//
// The config parser is lenient (a typo reads as the default), which is right
// for a file a person edits but wrong for a command: `zetty config set` must
// refuse what the Settings window could not have written. Each setting gets a
// descriptor saying what it accepts, how to read it from its model, and how
// to write it there.

/// A setting's value as `zetty config` shows it. JSON encodes the bare value.
public enum SettingValue: Codable, Equatable, Sendable {
    case string(String)
    case bool(Bool)
    case number(Double)
    case list([String])
    case null

    /// How a person reads it: no trailing `.0`, lists joined with ", ",
    /// nothing as "-".
    public var display: String {
        switch self {
        case .string(let s): return s
        case .bool(let b): return b ? "true" : "false"
        case .number(let n):
            return n == n.rounded() && abs(n) < 1e15 ? String(Int64(n)) : String(n)
        case .list(let items): return items.joined(separator: ", ")
        case .null: return "-"
        }
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let b = try? c.decode(Bool.self) { self = .bool(b) }
        else if let n = try? c.decode(Double.self) { self = .number(n) }
        else if let s = try? c.decode(String.self) { self = .string(s) }
        else { self = .list(try c.decode([String].self)) }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .string(let s): try c.encode(s)
        case .bool(let b): try c.encode(b)
        case .number(let n): try c.encode(n)
        case .list(let items): try c.encode(items)
        case .null: try c.encodeNil()
        }
    }
}

/// What a setting accepts.
public enum SettingKind: Equatable, Sendable {
    case bool
    case choice([String])
    case scheme
    case duration
    case positiveNumber
    case path
    case text
    case list
    /// A key that may appear on several lines (`bind`, `ghostty.keybind`).
    case repeatable

    public var name: String {
        switch self {
        case .bool: return "bool"
        case .choice: return "choice"
        case .scheme: return "scheme"
        case .duration: return "duration"
        case .positiveNumber: return "number"
        case .path: return "path"
        case .text: return "text"
        case .list: return "list"
        case .repeatable: return "repeatable"
        }
    }

    public var choices: [String]? {
        if case .choice(let c) = self { return c }
        return nil
    }

    /// true/false, on/off, yes/no, 1/0, any case; nil for anything else.
    public static func parseBool(_ raw: String) -> Bool? {
        switch raw.trimmingCharacters(in: .whitespaces).lowercased() {
        case "true", "on", "yes", "1": return true
        case "false", "off", "no", "0": return false
        default: return nil
        }
    }

    /// `off`, `<n>`, `<n>s`, `<n>m` or `<n>h` (seconds), the forms the file
    /// takes; nil for anything else, where the file parser would quietly
    /// read 0.
    public static func parseDuration(_ raw: String) -> TimeInterval? {
        var text = raw.trimmingCharacters(in: .whitespaces).lowercased()
        if text == "off" { return 0 }
        var scale = 1.0
        if text.hasSuffix("h") { scale = 3600; text.removeLast() }
        else if text.hasSuffix("m") { scale = 60; text.removeLast() }
        else if text.hasSuffix("s") { text.removeLast() }
        guard let value = Double(text), value >= 0, value.isFinite else { return nil }
        return value * scale
    }
}

/// When a change takes effect.
public enum SettingApplies: String, Codable, Sendable {
    case now
    case newPanes = "new-panes"
}

/// What the app knows that ZettyCore cannot: its color schemes, project
/// palette, agent accounts and SF Symbols.
public struct SettingContext: Sendable {
    public struct Account: Equatable, Sendable {
        public let id: String
        public let name: String
        public init(id: String, name: String) {
            self.id = id
            self.name = name
        }
    }

    /// The schemes Settings offers for `theme-dark` and `theme-light`.
    public var darkSchemeNames: [String]
    public var lightSchemeNames: [String]
    public var paletteIDs: [String]
    public var accounts: [Account]
    public var symbolExists: @Sendable (String) -> Bool

    public init(darkSchemeNames: [String], lightSchemeNames: [String], paletteIDs: [String],
                accounts: [Account], symbolExists: @escaping @Sendable (String) -> Bool) {
        self.darkSchemeNames = darkSchemeNames
        self.lightSchemeNames = lightSchemeNames
        self.paletteIDs = paletteIDs
        self.accounts = accounts
        self.symbolExists = symbolExists
    }
}

/// Why a `zetty config` change was not made: one line naming the key.
public struct SettingRefusal: Error, Equatable, Sendable {
    public let message: String
    public init(_ message: String) { self.message = message }
}

/// One setting: what it accepts, where it shows, and how it is read from and
/// written to its model.
public struct SettingDescriptor<Model>: Sendable {
    public let key: String
    public let kind: SettingKind
    public let group: String
    public let applies: SettingApplies
    public let defaultValue: SettingValue
    public let read: @Sendable (Model) -> SettingValue
    public let write: @Sendable (inout Model, String, SettingContext) throws(SettingRefusal) -> Void
    public let reset: @Sendable (inout Model) -> Void

    public init(key: String, kind: SettingKind, group: String, applies: SettingApplies = .now,
                defaultValue: SettingValue,
                read: @escaping @Sendable (Model) -> SettingValue,
                write: @escaping @Sendable (inout Model, String, SettingContext) throws(SettingRefusal) -> Void,
                reset: @escaping @Sendable (inout Model) -> Void) {
        self.key = key
        self.kind = kind
        self.group = group
        self.applies = applies
        self.defaultValue = defaultValue
        self.read = read
        self.write = write
        self.reset = reset
    }
}

// MARK: - Shared checks

enum SettingCheck {
    static func bool(_ key: String, _ raw: String) throws(SettingRefusal) -> Bool {
        guard let value = SettingKind.parseBool(raw) else {
            throw SettingRefusal("\(key): \"\(raw)\" is not true or false (also on/off, yes/no, 1/0)")
        }
        return value
    }

    /// The choice as listed (case ignored on input).
    static func choice(_ key: String, _ raw: String, _ choices: [String]) throws(SettingRefusal) -> String {
        let wanted = raw.trimmingCharacters(in: .whitespaces).lowercased()
        guard let match = choices.first(where: { $0.lowercased() == wanted }) else {
            throw SettingRefusal("\(key): \"\(raw)\" is not one of \(choices.joined(separator: ", "))")
        }
        return match
    }

    /// The scheme's own name (case ignored on input), from the axis `key`
    /// sets: theme-dark takes a dark scheme, theme-light a light one.
    static func scheme(_ key: String, _ raw: String, _ context: SettingContext) throws(SettingRefusal) -> String {
        let names = key == "theme-light" ? context.lightSchemeNames : context.darkSchemeNames
        let wanted = raw.trimmingCharacters(in: .whitespaces).lowercased()
        guard let match = names.first(where: { $0.lowercased() == wanted }) else {
            throw SettingRefusal("\(key): no such scheme \"\(raw)\" (\(names.joined(separator: ", ")))")
        }
        return match
    }

    static func duration(_ key: String, _ raw: String) throws(SettingRefusal) -> TimeInterval {
        guard let value = SettingKind.parseDuration(raw) else {
            throw SettingRefusal("\(key): \"\(raw)\" is not a duration (off, 90, 90s, 15m or 2h)")
        }
        return value
    }

    static func positive(_ key: String, _ raw: String) throws(SettingRefusal) -> Double {
        guard let value = Double(raw.trimmingCharacters(in: .whitespaces)), value > 0, value.isFinite else {
            throw SettingRefusal("\(key): \"\(raw)\" is not a number above 0")
        }
        return value
    }

    static func text(_ key: String, _ raw: String) throws(SettingRefusal) -> String {
        let value = raw.trimmingCharacters(in: .whitespaces)
        guard !value.isEmpty else { throw SettingRefusal("\(key): needs a value (zetty config unset \(key) for the default)") }
        try oneLine(key, value)
        return value
    }

    /// Refuses a line break of any kind (`\r\n` is one Swift Character, so
    /// this looks at scalars): the file is one setting per line, and a second
    /// line would be read as a key of its own.
    static func oneLine(_ key: String, _ raw: String) throws(SettingRefusal) {
        guard !raw.unicodeScalars.contains(where: CharacterSet.newlines.contains) else {
            throw SettingRefusal("\(key): a value is one line")
        }
    }

    static func items(_ raw: String) -> [String] {
        raw.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }
}
