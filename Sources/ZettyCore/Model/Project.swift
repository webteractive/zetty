import Foundation

public struct Tab: Codable, Sendable, Equatable, Identifiable {
    public let id: UUID
    public var title: String
    public var layout: Layout
    /// The pane that had focus when the tab was saved (nil in pre-existing
    /// files → restoration focuses the first surface).
    public var focusedSurfaceID: UUID?

    public init(id: UUID = UUID(), title: String, layout: Layout, focusedSurfaceID: UUID? = nil) {
        self.id = id
        self.title = title
        self.layout = layout
        self.focusedSurfaceID = focusedSurfaceID
    }
}

public struct Session: Codable, Sendable, Equatable, Identifiable {
    public let id: UUID
    public var title: String
    public var tabs: [Tab]
    /// The tab that was active when the session was saved. Missing in
    /// pre-existing files → 0.
    public var activeTabIndex: Int

    public init(id: UUID = UUID(), title: String, tabs: [Tab] = [], activeTabIndex: Int = 0) {
        self.id = id
        self.title = title
        self.tabs = tabs
        self.activeTabIndex = activeTabIndex
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(UUID.self, forKey: .id)
        title = try container.decode(String.self, forKey: .title)
        tabs = try container.decode([Tab].self, forKey: .tabs)
        activeTabIndex = try container.decodeIfPresent(Int.self, forKey: .activeTabIndex) ?? 0
    }
}

public struct Project: Codable, Sendable, Equatable, Identifiable {
    public let id: UUID
    public var name: String
    public var rootPath: String
    public var sortOrder: Int
    public var preserveSessions: Bool
    public var isHibernated: Bool
    public var isHome: Bool
    public var cloneSource: String?
    /// The `Space` this project belongs to, or nil when it renders in
    /// Projects. Never set for Home, Scratch, or clones.
    public var spaceID: UUID?
    /// See `ProjectRuntime.lastUsedAt` and `keptAwake`.
    public var lastUsedAt: Date?
    public var keptAwake: Bool
    public var sessions: [Session]
    /// New panes start on Zetty's own server when `zetty-server` is on
    /// (`ServerPanes.backend`); panes already on zmx stay there until their
    /// session ends.
    public var newPanesOnServer: Bool {
        get { storedNewPanesOnServer ?? false }
        set { storedNewPanesOnServer = newValue ? true : nil }
    }
    /// Optional so a workspace with no opted-in project is written as before.
    private var storedNewPanesOnServer: Bool?
    /// Switched onto Zetty's server (7j): the server holds this project's
    /// layout too, and the app sends it each change.
    public var serverOwned: Bool {
        get { storedServerOwned ?? false }
        set { storedServerOwned = newValue ? true : nil }
    }
    private var storedServerOwned: Bool?
    /// Handed to another Mac (`zetty move`), or a move that failed or may
    /// have landed: shown in the sidebar and `zetty status`. Absent in older
    /// files and for a project never moved.
    public var moved: ProjectMoveMark?

    public init(
        id: UUID = UUID(),
        name: String,
        rootPath: String,
        sortOrder: Int = 0,
        preserveSessions: Bool = false,
        isHibernated: Bool = false,
        isHome: Bool = false,
        cloneSource: String? = nil,
        spaceID: UUID? = nil,
        lastUsedAt: Date? = nil,
        keptAwake: Bool = false,
        sessions: [Session] = []
    ) {
        self.id = id
        self.name = name
        self.rootPath = rootPath
        self.sortOrder = sortOrder
        self.preserveSessions = preserveSessions
        self.isHibernated = isHibernated
        self.isHome = isHome
        self.cloneSource = cloneSource
        self.spaceID = spaceID
        self.lastUsedAt = lastUsedAt
        self.keptAwake = keptAwake
        self.sessions = sessions
    }

    private enum CodingKeys: String, CodingKey {
        case id, name, rootPath, sortOrder, preserveSessions, isHibernated, isHome, cloneSource, spaceID, lastUsedAt, keptAwake, sessions
        case storedNewPanesOnServer = "newPanesOnServer"
        case storedServerOwned = "serverOwned"
        case moved
    }

    /// Tolerant decode so workspace.json files written before a field existed
    /// still load (missing → default). Keys no longer known are ignored: an
    /// older Zetty wrote `isPinned`, gone with pinning (2026-11-12).
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(UUID.self, forKey: .id) ?? UUID()
        name = try c.decode(String.self, forKey: .name)
        rootPath = try c.decode(String.self, forKey: .rootPath)
        sortOrder = try c.decodeIfPresent(Int.self, forKey: .sortOrder) ?? 0
        preserveSessions = try c.decodeIfPresent(Bool.self, forKey: .preserveSessions) ?? false
        isHibernated = try c.decodeIfPresent(Bool.self, forKey: .isHibernated) ?? false
        isHome = try c.decodeIfPresent(Bool.self, forKey: .isHome) ?? false
        cloneSource = try c.decodeIfPresent(String.self, forKey: .cloneSource)
        spaceID = try c.decodeIfPresent(UUID.self, forKey: .spaceID)
        lastUsedAt = try c.decodeIfPresent(Date.self, forKey: .lastUsedAt)
        keptAwake = try c.decodeIfPresent(Bool.self, forKey: .keptAwake) ?? false
        sessions = try c.decodeIfPresent([Session].self, forKey: .sessions) ?? []
        storedNewPanesOnServer = try c.decodeIfPresent(Bool.self, forKey: .storedNewPanesOnServer)
        storedServerOwned = try c.decodeIfPresent(Bool.self, forKey: .storedServerOwned)
        moved = try c.decodeIfPresent(ProjectMoveMark.self, forKey: .moved)
    }
}
