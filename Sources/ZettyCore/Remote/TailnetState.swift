import Foundation

/// What Zetty's own Tailscale node is doing, in the terms Settings, the
/// notifications and the remote features need.
public enum TailnetState: Equatable, Sendable {
    /// Not running: both remote switches are off, or it stopped.
    case off
    case starting
    /// Waiting for a sign-in in the browser. The URL is nil until Tailscale
    /// has made one (or when it wasn't a Tailscale login page).
    case needsLogin(URL?)
    /// Signed in, but the tailnet's admin must approve this device.
    case needsApproval
    case running(TailscaleStatus)
    case failed(String)

    /// The node's own status, when it has one.
    public var status: TailscaleStatus? {
        if case .running(let status) = self { return status }
        return nil
    }

    /// For Zetty's log: the state without the sign-in link (it would enroll
    /// this Zetty in whoever's tailnet opens it).
    public var logDescription: String {
        switch self {
        case .off: "off"
        case .starting: "starting"
        case .needsLogin(let url): url == nil ? "needs sign-in" : "needs sign-in (page ready)"
        case .needsApproval: "needs admin approval"
        case .running(let status): "running as \(status.me?.hostName ?? "?"), \(status.peers.count) peers"
        case .failed(let message): "failed: \(message)"
        }
    }

    /// Only an https page on Tailscale's own site is ever opened.
    public static func loginURL(_ text: String) -> URL? {
        guard let url = URL(string: text), url.scheme == "https", let host = url.host?.lowercased(),
              host == "tailscale.com" || host.hasSuffix(".tailscale.com") else { return nil }
        return url
    }
}

/// Notices the moment a sign-in finishes: running after waiting for one,
/// even with a connecting step between. A normal start (no sign-in asked)
/// isn't one, and turning off or failing forgets the wait.
public struct TailnetSignInWatch: Sendable {
    private var waiting = false

    public init() {}

    /// True once, when `state` is the running that a sign-in led to.
    public mutating func note(_ state: TailnetState) -> Bool {
        switch state {
        case .needsLogin: waiting = true
        case .running:
            defer { waiting = false }
            return waiting
        case .off, .failed: waiting = false
        case .starting, .needsApproval: break
        }
        return false
    }
}
