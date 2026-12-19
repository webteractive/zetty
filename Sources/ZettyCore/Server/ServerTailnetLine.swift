import Foundation

/// Settings' line for the server's own Tailscale device (7m): what it says
/// and which button it offers, from the server's `TailnetInfo` state (nil:
/// the server did not answer).
public enum ServerTailnetLine {
    public enum Button: Equatable, Sendable {
        case signIn, signOut
    }

    public static func text(state: String?, name: String?, address: String?) -> String {
        switch state {
        case nil: return "The server is not running"
        case "Off", "Stopped": return "Not signed in"
        case "NeedsLogin", "NeedsMachineAuth": return "Waiting for you to sign in, in your browser"
        case "Starting": return "Starting…"
        case "Running":
            guard let name else { return "On Tailscale" }
            return address.map { "On Tailscale as \(name) (\($0))" } ?? "On Tailscale as \(name)"
        case let other?: return other
        }
    }

    public static func button(state: String?) -> Button? {
        switch state {
        case nil, "Starting": return nil
        case "Running": return .signOut
        default: return .signIn
        }
    }
}
