import Foundation

/// Which side runs a project's agent features. A Server Project's are
/// zettyd's: they keep going with the app quit, and the app doing them too
/// would act twice (a project put away twice, a wake typed twice).
public enum ServerProjectScope {
    /// The projects the app's own `hibernate-after` pass may consider:
    /// never a Server Project, which zettyd times.
    public static func appTimed(_ projects: [ProjectRuntime]) -> [ProjectRuntime] {
        projects.filter { !$0.serverOwned }
    }

    /// Whether zettyd's workspace holds the pane: a server pane of a Server
    /// Project. Only such a pane's agent jobs (⟳, handoff), agent reports
    /// and busy read go to zettyd. A pane Server Panes started in a project
    /// that is not switched is a session zettyd runs but does not hold (it
    /// answers "no pane"): the app's own core and board serve it, reaching
    /// the session through `ZmxRunner`'s server route.
    public static func zettydHolds(_ surface: Surface, in project: ProjectRuntime?) -> Bool {
        surface.onServer && project?.serverOwned == true
    }

    /// Panes split for a busy read, in order: the app core's (`zmx`: zmx
    /// panes and the server panes zettyd does not hold) and zettyd's.
    /// Whether the pane's screen and session are read from the server:
    /// every pane on it, whether or not this run has `built` a terminal
    /// for it (the session runs there either way).
    public static func readsFromServer(_ surface: Surface, built: Bool) -> Bool {
        built || surface.onServer
    }

    /// Whether status calls the pane live: a `terminal` in this app, or a
    /// pane zettyd holds in an awake project, whose session zettyd keeps
    /// running before the app shows it.
    public static func isLive(_ surface: Surface, in project: ProjectRuntime?, terminal: Bool) -> Bool {
        terminal || (zettydHolds(surface, in: project) && project?.isHibernated == false)
    }

    public static func busySplit(_ panes: [(Surface, ProjectRuntime?)]) -> (zmx: [UUID], server: [UUID]) {
        var zmx: [UUID] = []
        var server: [UUID] = []
        for (surface, project) in panes {
            if zettydHolds(surface, in: project) { server.append(surface.id) } else { zmx.append(surface.id) }
        }
        return (zmx, server)
    }

    /// A switched project as zettyd reads it: the app's `workspace.json`
    /// shape, plus what its settings file keeps: the `auto-hibernate`
    /// override, which zettyd's hibernate-after honors, and its environment,
    /// which the panes zettyd starts itself get. `data` is what a resend is
    /// compared by.
    public static func payload(_ project: Project, autoHibernate: Bool?,
                               env: [String: String] = [:]) -> (data: Data, json: [String: Any])? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        guard let encoded = try? encoder.encode(project),
              var json = try? JSONSerialization.jsonObject(with: encoded) as? [String: Any] else { return nil }
        if let autoHibernate { json["autoHibernate"] = autoHibernate }
        if !env.isEmpty { json["env"] = env }
        guard let data = try? JSONSerialization.data(withJSONObject: json, options: .sortedKeys) else { return nil }
        return (data, json)
    }
}

/// The app's view of a hibernate zettyd runs for a Server Project, read
/// from the feed's per-pane handoff words (`writing`, `ready`, `failed`)
/// and the project's hibernated flag.
public struct ServerHibernationRun: Equatable {
    public enum Step: Equatable {
        /// Still going (or not seen writing yet).
        case waiting
        /// Nothing writing now: the put-away is due, or it was called off.
        /// Ask again after a moment with `recheck`.
        case settling
        case putAway
        case failed(pane: String)
        case calledOff
    }

    public private(set) var sawWriting = false

    public init() {}

    /// `recheck`: this reading is the one taken a moment after `settling`.
    public mutating func step(hibernated: Bool, handoffs: [String: String], recheck: Bool) -> Step {
        if hibernated { return .putAway }
        if let failed = handoffs.first(where: { $0.value == "failed" }) { return .failed(pane: failed.key) }
        if handoffs.values.contains("writing") {
            sawWriting = true
            return .waiting
        }
        guard sawWriting else { return .waiting }
        return recheck ? .calledOff : .settling
    }
}
