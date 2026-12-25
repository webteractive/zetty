import Foundation

/// zettyd's tailnet info (`TailnetInfo`) as the app reads it: the strings
/// as zettyd sends them.
public struct ServerTailnetSnapshot: Equatable, Sendable {
    public let state: String
    public let authURL: String?
    public let error: String?

    public init(state: String, authURL: String?, error: String?) {
        self.state = state
        self.authURL = authURL
        self.error = error
    }
}

/// The machine's Zetty device, held by zettyd, as the app's `TailnetState`.
public enum ServerTailnetState {
    public static func from(info: ServerTailnetSnapshot?, status: TailscaleStatus?) -> TailnetState {
        guard let info else { return .failed("Zetty's server isn't running") }
        switch info.state {
        case "Running": return status.map(TailnetState.running) ?? .starting
        // Only an https page on Tailscale's own site is ever opened.
        case "NeedsLogin": return .needsLogin(info.authURL.flatMap(TailnetState.loginURL))
        case "NeedsMachineAuth": return .needsApproval
        case "KeychainLocked", "Starting": return .starting
        default:
            if let error = info.error, !error.isEmpty { return .failed(error) }
            return .off
        }
    }
}
