import AppKit
import ZettyCore

/// Which panes are on screen, for sessions shown on more than one Mac: a
/// server pane's session takes the smallest size among the views shown
/// (zetty-server.md, "Sizes"), so a pane in a background tab, or in a window
/// that is minimized, on another Space or covered, stops sizing it.
extension TerminalViewController {
    /// Whether `view` can be seen: in a window, not hidden, and that window at
    /// least partly on screen.
    static func isOnScreen(_ view: NSView) -> Bool {
        guard let window = view.window, !view.isHiddenOrHasHiddenAncestor else { return false }
        return window.isVisible && !window.isMiniaturized && window.occlusionState.contains(.visible)
    }

    /// Queues one pass for the end of this run-loop turn: a rebuild, a
    /// window's occlusion and the 3s poll may all ask at once.
    func setNeedsPaneVisibility() {
        guard !paneVisibilityQueued else { return }
        paneVisibilityQueued = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            paneVisibilityQueued = false
            updatePaneVisibility()
        }
    }

    /// Tells each server pane, and each pane showing another Mac's, whether it
    /// is on screen. Each sends only a change.
    func updatePaneVisibility() {
        serverPanes?.setShown { [weak self] id in
            self?.builtTerminalView(id).map(Self.isOnScreen) ?? false
        }
        remoteProjectController?.updateVisibility(isOnScreen: Self.isOnScreen)
    }

    /// A window going off screen or back (minimized, another Space, covered)
    /// posts its occlusion change; becoming key or not changes nothing seen.
    func observePaneVisibility(of window: NSWindow) {
        NotificationCenter.default.addObserver(self, selector: #selector(paneWindowOcclusionChanged(_:)),
                                               name: NSWindow.didChangeOcclusionStateNotification, object: window)
    }

    @objc private func paneWindowOcclusionChanged(_ note: Notification) {
        setNeedsPaneVisibility()
    }
}
