import Foundation

/// What the window shows as pending while another Mac carries out an edit
/// made from it, and the new pane to follow once that Mac shows it.
///
/// The view changes only from the other Mac's snapshots, so a mark lasts
/// until a snapshot shows the result, not just until the answer: the answer
/// comes about a second earlier, and a target that still looked present
/// would invite a second press that targets the same id again.
public struct RemoteEditTracker: Sendable {
    /// How long after its answer a mark waits for a snapshot to show the result.
    public static let followWait: TimeInterval = 5

    /// What a pending edit marks in the view.
    public enum Mark: Hashable, Sendable {
        case pane(String)
        /// A tab, by the id of its first pane.
        case tab(String)
        /// One new tab: nothing a second ⌘T could hit again, so each press
        /// is its own and ⌘T twice opens two, as it does locally.
        case newTab(Int)
        case project
    }

    private enum Expectation: Sendable {
        /// Every one of these panes is gone.
        case gone(Set<String>)
        /// The pane the answer names appears; the viewer follows it.
        case appears
        /// The pane is in a tab without any of these, its old tab's other
        /// panes: a break keeps the pane's id, so it already "appeared".
        case moves(String, from: Set<String>)
        case hibernated(Bool)
        /// Nothing visible changes: the answer is the result.
        case answer
    }

    private struct Entry: Sendable {
        let expectation: Expectation
        var answeredAt: Date?
        var follow: String?
    }

    private var entries: [Mark: Entry] = [:]
    /// The panes of the last snapshot seen. The serving Mac publishes a change
    /// at once, so the snapshot holding a new pane often beats the answer
    /// naming it, and no further snapshot need follow for a while.
    private var lastPanes: Set<String> = []
    private var lastProject: StatusSnapshot.Project?

    public init() {}

    public var pending: Set<Mark> { Set(entries.keys) }

    private var serial = 0

    /// What an edit marks as pending: its pane, its tab (by the tab's first
    /// pane), each new tab apart, or the project.
    public mutating func mark(for action: RemoteViewAction, in project: StatusSnapshot.Project?) -> Mark {
        switch action {
        case .closePane(let pane), .split(let pane, _), .breakPane(let pane), .restartAgent(let pane):
            return .pane(pane)
        case .closeTab(let pane):
            let tab = project?.tabs.first { $0.panes.contains { $0.id == pane } }
            return .tab(tab?.panes.first?.id ?? pane)
        case .newTab:
            serial += 1
            return .newTab(serial)
        case .hibernate, .wake:
            return .project
        }
    }

    /// False when that mark is already pending: the caller beeps and sends nothing.
    public mutating func begin(_ action: RemoteViewAction, mark: Mark, project: StatusSnapshot.Project?,
                               now: Date) -> Bool {
        guard entries[mark] == nil else { return false }
        // A pane whose tab is already closing is as good as gone.
        if let pane = Self.pane(of: action),
           entries.values.contains(where: { if case .gone(let closing) = $0.expectation { closing.contains(pane) } else { false } }) {
            return false
        }
        let expectation: Expectation
        switch action {
        case .closePane(let pane):
            expectation = .gone([pane])
        case .closeTab(let pane):
            let tab = project?.tabs.first { $0.panes.contains { $0.id == pane } }
            expectation = .gone(Set(tab?.panes.map(\.id) ?? [pane]))
        case .newTab, .split:
            expectation = .appears
        case .breakPane(let pane):
            let tab = project?.tabs.first { $0.panes.contains { $0.id == pane } }
            expectation = .moves(pane, from: Set(tab?.panes.map(\.id) ?? []).subtracting([pane]))
        case .restartAgent:
            expectation = .answer
        case .hibernate:
            expectation = .hibernated(true)
        case .wake:
            expectation = .hibernated(false)
        }
        entries[mark] = Entry(expectation: expectation)
        return true
    }

    /// Returns a pane to follow at once, when the last snapshot already
    /// showed the one this answer names.
    @discardableResult
    private static func moved(_ pane: String, awayFrom siblings: Set<String>,
                              in project: StatusSnapshot.Project?) -> Bool {
        guard let tab = project?.tabs.first(where: { $0.panes.contains { $0.id == pane } }) else { return false }
        return Set(tab.panes.map(\.id)).isDisjoint(with: siblings)
    }

    private static func pane(of action: RemoteViewAction) -> String? {
        switch action {
        case .closePane(let pane), .closeTab(let pane), .split(let pane, _), .breakPane(let pane),
             .restartAgent(let pane):
            return pane
        case .newTab, .hibernate, .wake:
            return nil
        }
    }

    public mutating func answered(_ mark: Mark, _ response: ControlResponse, now: Date) -> String? {
        guard var entry = entries[mark] else { return nil }
        if case .error = response { entries[mark] = nil; return nil }
        if case .answer = entry.expectation { entries[mark] = nil; return nil }
        entry.answeredAt = now
        if case .appears = entry.expectation, case .pane(let id) = response {
            if lastPanes.contains(id) {
                entries[mark] = nil
                return id
            }
            entry.follow = id
        }
        if case .moves(let pane, let siblings) = entry.expectation {
            if Self.moved(pane, awayFrom: siblings, in: lastProject) {
                entries[mark] = nil
                return pane
            }
            entry.follow = pane
        }
        entries[mark] = entry
        return nil
    }

    /// Applies a snapshot of the shown project (nil when it is gone). Returns
    /// a pane the viewer should now select and focus, when a followed one
    /// appeared. One that beat the answer is followed by `answered` instead.
    public mutating func saw(_ project: StatusSnapshot.Project?, now: Date) -> String? {
        let panes = Set(project?.tabs.flatMap(\.panes).map(\.id) ?? [])
        lastPanes = panes
        lastProject = project
        var followed: String?
        for (mark, entry) in entries {
            switch entry.expectation {
            case .gone(let closing):
                if closing.isDisjoint(with: panes) { entries[mark] = nil }
            case .appears:
                if let id = entry.follow, panes.contains(id) {
                    entries[mark] = nil
                    followed = id
                }
            case .moves(let pane, let siblings):
                if entry.answeredAt != nil, Self.moved(pane, awayFrom: siblings, in: project) {
                    entries[mark] = nil
                    followed = pane
                }
            case .hibernated(let asleep):
                guard let project, project.hibernated == asleep else { break }
                if asleep || !project.tabs.isEmpty { entries[mark] = nil }
            case .answer:
                break
            }
        }
        return followed
    }

    /// Drops marks whose answer came more than `followWait` ago without a
    /// snapshot showing the result. A mark still waiting for its answer stays:
    /// the answer always comes, as an error at worst.
    public mutating func expire(now: Date) {
        for (mark, entry) in entries {
            if let answered = entry.answeredAt, now.timeIntervalSince(answered) > Self.followWait {
                entries[mark] = nil
            }
        }
    }
}
