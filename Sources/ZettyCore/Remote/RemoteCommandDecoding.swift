import Foundation

/// How the serving Mac reads a `zetty remote run` command: strictly.
///
/// The two Macs update on their own schedules, so the asking Mac is often
/// newer. `ControlRequest` decoding is lenient on purpose (an unknown key is
/// ignored, an unknown `wake` word reads as the default), which is right for
/// this Mac's own CLI and wrong here: an older Mac would run a different
/// command than the one asked for, and nothing would say so. So the request
/// is decoded, encoded again, and every key the sender sent must come back
/// with the same value. Keys only in the re-encoding are defaults an older
/// sender left out, which decoding already fills in. A key this build
/// doesn't know at all is fine while it is unset (false, null, empty): most
/// fields are encoded even at their default, so a flag a newer build adds
/// would otherwise break its verb for every older Mac. New fields must
/// therefore default to one of those (control-cli.md).
public enum RemoteCommandDecoding {
    /// `askerVersion` is the asking Mac's Zetty, from its hello: when it is
    /// the older one, it is the one the refusal tells to update.
    public static func decode(_ json: String, machine: String, zettyVersion: String,
                              askerVersion: String? = nil) -> Result<ControlRequest, RemoteRunRefusal> {
        let update = askerVersion.map { isOlder($0, than: zettyVersion) } == true
            ? "update this Mac (it runs \(askerVersion ?? ""))" : "update it"
        guard let sent = object(from: Data(json.utf8)) else {
            return .failure(RemoteRunRefusal(message: "\(machine) couldn't read the command"))
        }
        let command = sent["command"] as? String ?? "?"
        let request: ControlRequest
        do {
            request = try JSONDecoder().decode(ControlRequest.self, from: Data(json.utf8))
        } catch ControlError.protocolError(let message) where message.hasPrefix("unknown command") {
            return .failure(RemoteRunRefusal(
                message: "\(machine)'s Zetty (\(zettyVersion)) doesn't know `\(command)`; \(update)"))
        } catch {
            return .failure(RemoteRunRefusal(
                message: "\(machine)'s Zetty (\(zettyVersion)) couldn't read `\(command)`; \(update)"))
        }
        guard let data = try? JSONEncoder().encode(request), let read = object(from: data) else {
            return .failure(RemoteRunRefusal(message: "\(machine) couldn't read the command"))
        }
        if let key = firstDifference(sent: sent, read: read) {
            return .failure(RemoteRunRefusal(
                message: "\(machine)'s Zetty (\(zettyVersion)) doesn't understand `\(flag(forKey: key))` "
                    + "for `\(command)`; \(update)"))
        }
        return .success(request)
    }

    /// The flag a person typed for a request key: the few spelled
    /// differently by name, the rest as `--kebab-case` (also the best guess
    /// for a key a newer build added).
    public static func flag(forKey key: String) -> String {
        let named: [String: String] = [
            "wholeTab": "--tab", "asker": "--self", "asking": "--self", "handoff": "--no-handoff",
            "wake": "--fresh/--shell", "gitInit": "--git", "vertical": "--horizontal",
            "target": "--pane/--cwd", "kind": "--pane/--cwd", "value": "--pane/--cwd",
            "colorID": "--color", "glyph": "--icon", "on": "--on/--off",
        ]
        if let flag = named[key] { return flag }
        var kebab = ""
        for character in key {
            if character.isUppercase { kebab += "-" + character.lowercased() } else { kebab.append(character) }
        }
        return "--" + kebab
    }

    /// True when version `a` is older than `b`, comparing dotted numbers
    /// ("0.1.9" < "0.1.10"). Anything not numeric ("dev") is never older.
    public static func isOlder(_ a: String, than b: String) -> Bool {
        func parts(_ v: String) -> [Int]? {
            let numbers = v.split(separator: ".").map { Int($0) }
            return numbers.contains(nil) || numbers.isEmpty ? nil : numbers.compactMap { $0 }
        }
        guard let x = parts(a), let y = parts(b) else { return false }
        for i in 0..<max(x.count, y.count) {
            let l = i < x.count ? x[i] : 0, r = i < y.count ? y[i] : 0
            if l != r { return l < r }
        }
        return false
    }

    private static func object(from data: Data) -> [String: Any]? {
        (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
    }

    /// The first key `sent` has that `read` lacks or holds differently,
    /// looking inside nested objects (`target`, `request`). Sorted, so the
    /// answer doesn't depend on dictionary order.
    private static func firstDifference(sent: [String: Any], read: [String: Any]) -> String? {
        for key in sent.keys.sorted() {
            guard let theirs = sent[key] else { continue }
            guard let ours = read[key] else {
                if isUnset(theirs) { continue }
                return key
            }
            if let theirObject = theirs as? [String: Any] {
                guard let ourObject = ours as? [String: Any] else { return key }
                if let nested = firstDifference(sent: theirObject, read: ourObject) { return nested }
            } else if !(theirs as AnyObject).isEqual(ours) {
                return key
            }
        }
        return nil
    }

    /// A JSON value that asks for nothing: null, false, or empty. Not 0,
    /// which is a real count or slot as often as a default.
    private static func isUnset(_ value: Any) -> Bool {
        switch value {
        case is NSNull: return true
        case let number as NSNumber where CFGetTypeID(number) == CFBooleanGetTypeID(): return !number.boolValue
        case let text as String: return text.isEmpty
        case let list as [Any]: return list.isEmpty
        case let object as [String: Any]: return object.isEmpty
        default: return false
        }
    }
}
