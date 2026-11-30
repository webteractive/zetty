import Foundation

/// The tab a window's Tab broadcast was turned on in, while it shows another
/// Mac's project. Snapshot tabs have no id, so the tab is known by its panes
/// as last seen, moved on with each snapshot (`following`). Never by its
/// position: a tab closing or opening before it on that Mac would otherwise
/// move every keystroke to a different tab's panes, agents included. Nor by
/// one pane: that pane broken out to a tab of its own would take broadcast
/// with it.
public struct RemoteBroadcastBinding: Equatable, Sendable {
    /// The shown project's key (machine and project).
    public let project: String
    /// The tab's panes in the last snapshot seen.
    public let panes: Set<String>

    /// Nil for a tab with no panes: there is nothing to type into.
    public init?(project: String, tab: StatusSnapshot.Tab) {
        guard !tab.panes.isEmpty else { return nil }
        self.project = project
        panes = Set(tab.panes.map(\.id))
    }

    /// Whether typing in `tab` of `project` goes to all of its panes.
    public func covers(project: String, tab: StatusSnapshot.Tab?) -> Bool {
        guard project == self.project, let tab else { return false }
        return tab.panes.contains { panes.contains($0.id) }
    }

    /// The binding against the project's next snapshot: the tab holding
    /// most of its panes, with that tab's panes now (splits join, closes
    /// leave). Nil once no tab holds any (the tab or the project closed), or
    /// two hold as many (a two-pane tab broken in two: either could be it):
    /// the switch then ends rather than wait, unseen, to come back on.
    public func following(_ project: StatusSnapshot.Project?) -> RemoteBroadcastBinding? {
        let counted = (project?.tabs ?? []).map { tab in (tab, tab.panes.filter { panes.contains($0.id) }.count) }
        guard let most = counted.map(\.1).max(), most > 0 else { return nil }
        let holding = counted.filter { $0.1 == most }
        guard holding.count == 1 else { return nil }
        return RemoteBroadcastBinding(project: self.project, tab: holding[0].0)
    }
}
