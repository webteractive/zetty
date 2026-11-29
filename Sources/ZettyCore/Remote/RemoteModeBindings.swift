import Foundation

/// What a key binding does while another Mac's project is showing.
/// Navigation, zoom and the Tab broadcast act on this window's view of it;
/// the structural keys edit that Mac's project through `zetty remote run`'s
/// path (phase 4). Everything else is unavailable, and must never reach the
/// hidden local project instead.
public enum RemoteModeBindings {
    public enum Effect: Equatable, Sendable {
        case focus(FocusDirection)
        case cycleFocus
        case nextTab
        case previousTab
        case selectTab(Int)
        /// Sent to that Mac as an edit of its project.
        case edit(RemoteViewCommand)
        /// Zoom the focused pane in this window's view only.
        case zoom
        /// Toggle broadcast across the shown remote tab's panes.
        case broadcastTab
        /// Prefix housekeeping, handled as usual.
        case passThrough
        /// Beep and do nothing.
        case unavailable
    }

    public static func effect(of command: BindingCommand) -> Effect {
        switch command {
        case .focusLeft: return .focus(.left)
        case .focusRight: return .focus(.right)
        case .focusUp: return .focus(.up)
        case .focusDown: return .focus(.down)
        case .cyclePanes: return .cycleFocus
        case .nextTab: return .nextTab
        case .previousTab: return .previousTab
        case .selectTab(let index): return .selectTab(index)
        case .cancelPrefix, .sendPrefixLiteral: return .passThrough
        case .closePane: return .edit(.closePane)
        case .newTab: return .edit(.newTab)
        case .splitVertical: return .edit(.splitVertical)
        case .splitHorizontal: return .edit(.splitHorizontal)
        case .breakPane: return .edit(.breakPane)
        case .zoomPane: return .zoom
        // Only the Tab scope reaches another Mac's panes, so cycling is on/off.
        case .broadcastToggle, .broadcastCycle: return .broadcastTab
        // Rename (no verb yet), file tree, the wider broadcast scopes, tiles,
        // copy mode and the prefix paste. ⌘V still pastes through the
        // terminal view itself.
        default: return .unavailable
        }
    }

    /// A command-palette entry for the shown remote project.
    public struct PaletteEntry: Equatable, Sendable {
        public let glyph: String
        public let label: String
        public let kbd: String
        public let effect: Effect
    }

    /// What the palette offers in place of its tab and pane verbs while
    /// another Mac's project shows: the same navigation the prefix keys do,
    /// with "Go to Tab" naming that project's tabs. The local verbs would
    /// act on the hidden local project instead.
    /// `canEdit` adds the edits that go to that Mac, when it takes commands.
    public static func paletteEntries(tabTitles: [String], selectedTab: Int,
                                      canEdit: Bool = false) -> [PaletteEntry] {
        var entries = [
            PaletteEntry(glyph: "→", label: "Next Tab", kbd: "⌘}", effect: .nextTab),
            PaletteEntry(glyph: "←", label: "Previous Tab", kbd: "⌘{", effect: .previousTab),
        ]
        for (index, title) in tabTitles.enumerated() where index != selectedTab {
            entries.append(PaletteEntry(glyph: "▸", label: "Go to Tab: \(title)", kbd: "", effect: .selectTab(index + 1)))
        }
        return entries + [
            PaletteEntry(glyph: "←", label: "Focus Pane Left", kbd: "⌃B h", effect: .focus(.left)),
            PaletteEntry(glyph: "→", label: "Focus Pane Right", kbd: "⌃B l", effect: .focus(.right)),
            PaletteEntry(glyph: "↑", label: "Focus Pane Up", kbd: "⌃B k", effect: .focus(.up)),
            PaletteEntry(glyph: "↓", label: "Focus Pane Down", kbd: "⌃B j", effect: .focus(.down)),
            PaletteEntry(glyph: "↺", label: "Cycle Pane Focus", kbd: "⌃B o", effect: .cycleFocus),
            PaletteEntry(glyph: "⤢", label: "Zoom Pane", kbd: "⌃B z", effect: .zoom),
        ] + (canEdit ? [
            PaletteEntry(glyph: "+", label: "New Tab", kbd: "⌘T", effect: .edit(.newTab)),
            PaletteEntry(glyph: "▮", label: "Split Right", kbd: "⌘D", effect: .edit(.splitVertical)),
            PaletteEntry(glyph: "▬", label: "Split Down", kbd: "⇧⌘D", effect: .edit(.splitHorizontal)),
            PaletteEntry(glyph: "×", label: "Close Pane", kbd: "⌘W", effect: .edit(.closePane)),
            PaletteEntry(glyph: "↗", label: "Break Pane into Tab", kbd: "⌥⌘T", effect: .edit(.breakPane)),
        ] : [])
    }
}

/// A structural key pressed on another Mac's project (`Effect.edit`).
public enum RemoteViewCommand: Equatable, Sendable {
    case closePane, newTab, splitVertical, splitHorizontal, breakPane
}
