import Foundation

/// `zetty migrate`: which projects are switched to Zetty's server and which
/// panes move there from zmx (spec 2026-12-28-zetty-migrate-design.md). The
/// moves themselves are the zmx move pipeline with target `.server`
/// (`ZmxMigrationPolicy`).
public enum ServerMigration {
    /// How long the server may take to answer after `zetty-server` is turned
    /// on before the command gives up, with nothing switched.
    public static let serverStartWait: TimeInterval = 20

    /// The reason a pane of a project that doesn't preserve its sessions is
    /// left: it runs a plain shell, so moving it would only end that shell.
    public static let notPreserved = "it isn't preserved, so it has no session to move"
    /// The reason the pane `zetty migrate` runs in is left.
    public static let askingPane = "it is running zetty migrate; run it from another pane to move this one"

    /// Reasons a rerun cannot change: no "run it again" hint for them.
    public static let permanentReasons: Set<String> = [notPreserved, askingPane]

    public struct PaneFacts: Equatable, Sendable {
        public let id: UUID
        public let onServer: Bool
        public init(id: UUID, onServer: Bool) {
            self.id = id
            self.onServer = onServer
        }
    }

    public struct ProjectFacts: Equatable, Sendable {
        public let id: UUID
        public let name: String
        public let isHome: Bool
        public let isScratch: Bool
        public let isHibernated: Bool
        /// Its panes run in zmx (resolved `preserve-sessions`).
        public let preserves: Bool
        public let serverOwned: Bool
        public let newPanesOnServer: Bool
        public let panes: [PaneFacts]

        public init(id: UUID, name: String, isHome: Bool, isScratch: Bool, isHibernated: Bool,
                    preserves: Bool, serverOwned: Bool, newPanesOnServer: Bool, panes: [PaneFacts]) {
            self.id = id
            self.name = name
            self.isHome = isHome
            self.isScratch = isScratch
            self.isHibernated = isHibernated
            self.preserves = preserves
            self.serverOwned = serverOwned
            self.newPanesOnServer = newPanesOnServer
            self.panes = panes
        }
    }

    public enum Scope: Equatable, Sendable {
        case all
        /// A project's name or id prefix, as `zetty config --project` reads it.
        case project(String)
        /// A pane's short id prefix, as `zetty zmx migrate` reads it.
        case pane(String)
    }

    public struct Plan: Equatable, Sendable {
        /// Projects to make Server Projects, hibernated ones included (they
        /// wake on the server).
        public var switchOn: [UUID] = []
        /// Projects whose Server Panes is turned on: a Server Project whose
        /// Server Panes was unticked, else its moved panes would start in
        /// zmx again.
        public var serverPanesOn: [UUID] = []
        /// Each pane to move, with its project.
        public var panes: [UUID: UUID] = [:]
        /// Panes that cannot move at all, with the reason.
        public var left: [ServerMigrationReport.Pane] = []
    }

    /// What `scope` switches and moves. Scratch projects are never in it;
    /// panes come only from awake projects, and one already on the server
    /// is skipped. `asker`, the pane running the command, is left whatever
    /// the probe sees. `matchProject` resolves a project name (the
    /// workspace's `project(matching:)`).
    public static func plan(_ projects: [ProjectFacts], scope: Scope, asker: UUID? = nil,
                            matchProject: (String) -> Result<UUID, SettingRefusal>)
        -> Result<Plan, ControlError> {
        let eligible = projects.filter { !$0.isScratch }
        var targets: [ProjectFacts]
        var onlyPane: UUID?
        switch scope {
        case .all:
            targets = eligible
        case .project(let query):
            switch matchProject(query) {
            case .failure(let refusal): return .failure(.protocolError(refusal.message))
            case .success(let id):
                guard let found = eligible.first(where: { $0.id == id }) else {
                    return .failure(.protocolError("\(query) is a scratch project, which stays where it is"))
                }
                targets = [found]
            }
        case .pane(let prefix):
            let wanted = prefix.lowercased()
            let named = eligible.flatMap { project in
                project.panes.filter { SessionPersistence.shortID(for: $0.id).hasPrefix(wanted) }
                    .map { (project, $0.id) }
            }
            guard let first = named.first else { return .failure(.noSuchPane("no pane matches id \"\(prefix)\"")) }
            guard named.count == 1 else {
                return .failure(.ambiguous("id \"\(prefix)\" matches \(named.count) panes"))
            }
            targets = [first.0]
            onlyPane = first.1
        }
        var plan = Plan()
        for project in targets {
            if !project.serverOwned {
                // Home too: a Server Project like any other. The switch
                // turns Server Panes on itself.
                plan.switchOn.append(project.id)
            } else if !project.newPanesOnServer {
                plan.serverPanesOn.append(project.id)
            }
            guard !project.isHibernated else { continue }
            for pane in project.panes where !pane.onServer && (onlyPane == nil || onlyPane == pane.id) {
                if pane.id == asker {
                    plan.left.append(.init(pane: SessionPersistence.shortID(for: pane.id),
                                           project: project.name, reason: askingPane))
                } else if project.preserves {
                    plan.panes[pane.id] = project.id
                } else {
                    plan.left.append(.init(pane: SessionPersistence.shortID(for: pane.id),
                                           project: project.name, reason: notPreserved))
                }
            }
        }
        return .success(plan)
    }

    /// The plan's panes whose project is on the server now: a project whose
    /// switch was refused keeps every pane in zmx.
    public static func panesToMove(_ plan: Plan, refused: Set<UUID>) -> [UUID] {
        plan.panes.filter { !refused.contains($0.value) }.map(\.key)
            .sorted { $0.uuidString < $1.uuidString }
    }
}
