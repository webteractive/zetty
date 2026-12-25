import Foundation

/// How often the app asks zettyd how the machine's Zetty device stands:
/// often while it comes up or waits for a sign-in, rarely once it runs.
public enum TailnetPoll {
    public static func interval(for state: TailnetState) -> TimeInterval {
        if case .running = state { return 10 }
        return 2
    }
}

/// What a caller zettyd hands this app hears when it won't be served.
public enum RemoteServing {
    /// Nil while this Mac serves its projects (`zetty-serve`).
    public static func refusal(serving: Bool, machine: String) -> String? {
        serving ? nil : "\(machine) isn't sharing its projects"
    }
}
