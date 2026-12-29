import Foundation

// The template ⇄ tabs walk. Folders are taken as given: the config core
// makes a template's folders absolute (falling back to the root for one that
// is gone) before it is built here (`resolve_layout`), and makes a capture's
// relative to the root after (`capture_layout`).

extension LayoutTemplate {
    /// Snapshots a live arrangement, each pane's folder absolute, its
    /// recorded command carried forward (best effort: panes opened by hand
    /// have none). `capture_layout` relativizes it to the project.
    public static func capture(from tabList: TabList) -> LayoutTemplate {
        LayoutTemplate(tabs: tabList.trees.map { TemplateTab(root: templateNode(from: $0.layout.root)) })
    }

    private static func templateNode(from node: SurfaceNode) -> TemplateNode {
        switch node {
        case .leaf(let surface):
            return .pane(workingDir: surface.workingDir, command: surface.command)
        case .split(let direction, let ratio, let first, let second):
            return .split(direction: direction, ratio: ratio,
                          first: templateNode(from: first), second: templateNode(from: second))
        }
    }

    /// A fresh `TabList` (every pane a NEW surface id) and the startup
    /// commands keyed by those ids for injection after the spawn; nil when
    /// the template has no tabs. `rootPath` is the list's default folder.
    public func tabList(rootPath: String) -> (tabList: TabList, commands: [UUID: String])? {
        guard !tabs.isEmpty else { return nil }
        var commands: [UUID: String] = [:]
        let trees = tabs.map { tab -> PaneTree in
            let root = Self.surfaceNode(from: tab.root, commands: &commands)
            return PaneTree(layout: Layout(root: root), focusedSurfaceID: root.surfaces.first?.id ?? UUID())
        }
        guard let list = TabList(restoring: trees, activeIndex: 0, defaultWorkingDir: rootPath) else { return nil }
        return (list, commands)
    }

    private static func surfaceNode(from node: TemplateNode, commands: inout [UUID: String]) -> SurfaceNode {
        switch node {
        case .pane(let workingDir, let command):
            let surface = Surface(workingDir: workingDir, command: command)
            if let command { commands[surface.id] = command }
            return .leaf(surface)
        case .split(let direction, let ratio, let first, let second):
            return .split(direction: direction, ratio: ratio,
                          first: surfaceNode(from: first, commands: &commands),
                          second: surfaceNode(from: second, commands: &commands))
        }
    }
}
