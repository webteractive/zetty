import Foundation

/// The tab a window's Tab broadcast was turned on in, while it shows another
/// Mac's project. Snapshot tabs have no id, so the tab is known by the pane
/// that was first in it (as `RemoteEditTracker` names a tab). Never by its
/// position: a tab closing or opening before it on that Mac would otherwise
/// move every keystroke to a different tab's panes, agents included.
public struct RemoteBroadcastBinding: Equatable, Sendable {
    /// The shown project's key (machine and project).
    public let project: String
    public let anchor: String

    /// Nil for a tab with no panes: there is nothing to type into.
    public init?(project: String, tab: StatusSnapshot.Tab) {
        guard let first = tab.panes.first?.id else { return nil }
        self.project = project
        anchor = first
    }

    /// Whether typing in `tab` of `project` goes to all of its panes.
    public func covers(project: String, tab: StatusSnapshot.Tab?) -> Bool {
        guard project == self.project, let tab else { return false }
        return tab.panes.contains { $0.id == anchor }
    }

    /// False once the tab is gone from the project (its first pane closed or
    /// the project with it): the switch then ends rather than wait, unseen,
    /// to come back on.
    public func isAlive(in project: StatusSnapshot.Project?) -> Bool {
        project?.tabs.contains { tab in tab.panes.contains { $0.id == anchor } } ?? false
    }
}
