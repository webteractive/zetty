import Foundation

/// How often the app asks zettyd how the machine's Zetty device stands:
/// often while it comes up or waits for a sign-in, rarely once it runs.
public enum TailnetPoll {
    /// The name to send zettyd on this poll: the one wanted until zettyd has
    /// taken it (a first launch or an upgrade finds zettyd not up yet).
    public static func nameToSend(wanted: String?, taken: String?) -> String? {
        guard let wanted, wanted != taken else { return nil }
        return wanted
    }

    public static func interval(for state: TailnetState) -> TimeInterval {
        if case .running = state { return 10 }
        return 2
    }
}

/// What a caller zettyd hands this app hears when it won't be served.
public enum RemoteServing {
    /// The Mac's one Zetty device is wanted (zettyd running, the app polling
    /// it and offering its sign-in) while any of `zetty-server`,
    /// `zetty-serve` and `zetty-remote-machines` is on.
    public static func deviceWanted(server: Bool, serve: Bool, showMachines: Bool) -> Bool {
        server || serve || showMachines
    }

    /// Why the device isn't up, for `zetty remote list`; nil while it is
    /// up or on its way (and while it isn't wanted at all).
    public static func problem(_ state: TailnetState) -> String? {
        switch state {
        case .failed(let why): why
        case .needsLogin: "not signed in (Settings → Remote → Sign In…, or zetty remote sign-in)"
        case .needsApproval: "waiting for your tailnet's admin to approve this Mac"
        case .running, .starting, .off: nil
        }
    }

    /// What a caller zettyd handed over hears while this Mac has no server
    /// to take it: not sharing, or (sharing on) still starting.
    public static func callerRefusal(sharing: Bool, machine: String) -> String {
        sharing ? "Zetty on \(machine) is still starting: try again in a moment"
            : "\(machine) isn't sharing its projects"
    }
}
