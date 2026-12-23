import Foundation
import GhosttyKit
import ZettyCore

/// Asks libghostty whether it accepts a set of Ghostty lines, before
/// `zetty config set ghostty.<key>` saves them. libghostty validates
/// all-or-nothing: one line it rejects drops every custom setting, the
/// per-surface `command` included (`configuration.md`), so a rejected line
/// is refused rather than written.
///
/// It loads the lines the way libghostty-spm's controller does (a file,
/// `ghostty_config_load_file`, `finalize`, then the diagnostics), through
/// the C API: a `TerminalController` needs its resource bundle, which only
/// the app carries.
public enum GhosttyConfigCheck {
    /// libghostty's complaint about `directives`, or nil when it takes them.
    public static func issue(for directives: [GhosttyDirective]) -> String? {
        guard !directives.isEmpty else { return nil }
        do { try Ghostty.initializeRuntime() } catch { return "libghostty could not start: \(error)" }
        let text = directives.map { "\($0.key) = \($0.value)" }.joined(separator: "\n") + "\n"
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("zetty-config-check-\(UUID().uuidString).conf")
        do { try text.write(to: url, atomically: true, encoding: .utf8) } catch {
            return "could not check the Ghostty lines: \(error.localizedDescription)"
        }
        defer { try? FileManager.default.removeItem(at: url) }
        guard let config = ghostty_config_new() else { return "libghostty could not make a config" }
        defer { ghostty_config_free(config) }
        ghostty_config_load_file(config, url.path)
        ghostty_config_finalize(config)
        let messages = (0 ..< ghostty_config_diagnostics_count(config)).compactMap { index -> String? in
            // Optional in some libghostty builds, not in others.
            let message: UnsafePointer<CChar>? = ghostty_config_get_diagnostic(config, index).message
            // "<file>:<line>:<what>" names our temporary file; keep <what>.
            return message.map { String(cString: $0) }.map { text in
                guard text.hasPrefix(url.path + ":") else { return text }
                let rest = text.dropFirst(url.path.count + 1)
                return String(rest.drop { $0.isNumber }.drop { $0 == ":" })
            }
        }
        return messages.isEmpty ? nil : messages.joined(separator: " | ")
    }
}
