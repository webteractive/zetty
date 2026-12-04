import AppKit

/// An alert in a window of its own: the Launch at login offer after a
/// recovery, and the error when turning it on fails.
///
/// Not a sheet and not `runModal`, for the reason `StartupCommandPrompt`
/// gives: AppKit refuses `NSApp.terminate` while a sheet is up, before
/// `applicationShouldTerminate` is even asked. The offer appears at launch
/// with nobody necessarily at the Mac (the login item, after a power cut), and
/// as a sheet it stalled `zetty quit`, SIGTERM and a restart or shutdown until
/// someone answered it (final review hand check, 2026-12-04). Quitting with a
/// prompt open answers nothing: `choose` is never called.
final class FloatingPrompt: NSObject {
    /// Open prompts, kept alive until answered.
    private static var open: Set<FloatingPrompt> = []

    private let alert = NSAlert()
    private let choose: (Int) -> Void

    /// `choose` gets the index into `buttons` of the one clicked; the first
    /// is the default (Return).
    static func present(message: String, informative: String, buttons: [String],
                        style: NSAlert.Style = .informational,
                        over parent: NSWindow?, choose: @escaping (Int) -> Void = { _ in }) {
        let prompt = FloatingPrompt(message: message, informative: informative, buttons: buttons,
                                    style: style, choose: choose)
        open.insert(prompt)
        prompt.show(over: parent)
    }

    private init(message: String, informative: String, buttons: [String],
                 style: NSAlert.Style, choose: @escaping (Int) -> Void) {
        self.choose = choose
        super.init()
        alert.messageText = message
        alert.informativeText = informative
        alert.alertStyle = style
        for (index, title) in buttons.enumerated() {
            let button = alert.addButton(withTitle: title)
            button.tag = index
            button.target = self
            button.action = #selector(chosen(_:))
        }
    }

    private func show(over parent: NSWindow?) {
        alert.layout()
        let window = alert.window
        // Above the main window so a click there doesn't bury it; hidden while
        // Zetty is in the background, back when it returns.
        window.level = .floating
        window.hidesOnDeactivate = true
        if let parent {
            let frame = parent.frame
            window.setFrameOrigin(NSPoint(x: frame.midX - window.frame.width / 2,
                                          y: frame.midY - window.frame.height / 2))
        } else {
            window.center()
        }
        window.makeKeyAndOrderFront(nil)
    }

    @objc private func chosen(_ sender: NSButton) {
        alert.window.orderOut(nil)
        Self.open.remove(self)
        choose(sender.tag)
    }
}
