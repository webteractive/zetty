import Foundation

/// The macOS grants pane programs need, as the server's holder identity
/// (`co.webteractive.zetty.session`) holds them: a session's programs are
/// charged to their holder, so one grant to it reaches every pane. The app
/// keeps its own grants for what the app itself does.
public enum HolderGrant: String, CaseIterable, Sendable {
    case fullDisk = "full_disk"
    case accessibility
    case screenRecording = "screen_recording"

    public var title: String {
        switch self {
        case .fullDisk: "Full Disk Access"
        case .accessibility: "Accessibility"
        case .screenRecording: "Screen Recording"
        }
    }

    /// Why a pane program needs it, in a line.
    public var why: String {
        switch self {
        case .fullDisk: "Lets pane programs read Documents, Desktop, Downloads and external drives without asking each time."
        case .accessibility: "Lets pane programs control other apps and read their windows."
        case .screenRecording: "Lets pane programs take screenshots and see other windows."
        }
    }

    /// The System Settings pane where it is switched on.
    public var settingsURL: URL {
        let anchor = switch self {
        case .fullDisk: "Privacy_AllFiles"
        case .accessibility: "Privacy_Accessibility"
        case .screenRecording: "Privacy_ScreenCapture"
        }
        return URL(string: "x-apple.systempreferences:com.apple.preference.security?\(anchor)")!
    }

    /// Whether macOS has a prompt for it. Full Disk Access has none: the
    /// holder is added in System Settings.
    public var canPrompt: Bool { self != .fullDisk }

    /// What the row's button does. macOS shows its prompt once per
    /// identity, so after an ask that left the grant missing (`asked`), or
    /// for a grant with no prompt, it opens System Settings.
    public func action(status: GrantStatus, asked: Bool) -> GrantAction {
        status == .missing && canPrompt && !asked ? .ask : .openSettings
    }

    /// The grants that cannot be given ahead of time, in one line.
    public static let askedOnFirstUse =
        "Automation, the camera, the microphone and the local network are asked for "
        + "by macOS the first time a pane program uses them."

    /// The three rows, in order, from the server's `Permissions` report;
    /// a grant the report does not name, or names oddly, is unknown.
    public static func rows(report: [String: Any]?) -> [HolderGrantRow] {
        var found: [HolderGrant: GrantStatus] = [:]
        for entry in report?["grants"] as? [[String: Any]] ?? [] {
            guard let grant = (entry["kind"] as? String).flatMap(HolderGrant.init(rawValue:)) else { continue }
            found[grant] = (entry["status"] as? String).flatMap(GrantStatus.init(rawValue:)) ?? .unknown
        }
        return allCases.map { HolderGrantRow(grant: $0, status: found[$0] ?? .unknown) }
    }
}

public enum GrantAction: Sendable {
    case ask, openSettings
}

public enum GrantStatus: String, Sendable {
    case granted, missing, unknown
}

public struct HolderGrantRow: Equatable, Sendable {
    public let grant: HolderGrant
    public let status: GrantStatus

    public init(grant: HolderGrant, status: GrantStatus) {
        self.grant = grant
        self.status = status
    }
}
