import AppKit
import ZettyCore
import ZettyServer

/// Settings' list of the macOS grants pane programs get through the server's
/// holder identity (`zetty-holder`), with a live status for each and a button
/// that asks as that identity (`ServerPermissions`). Shown only while the
/// server setting is on. Nothing here is required, and nothing is modal: a
/// missing grant, or a server that does not answer, only shows as such.
@MainActor
final class HolderGrantsView: NSStackView {
    /// The server's socket, or nil while there is none.
    var socketProvider: (() -> String?)?

    @MainActor private struct Row {
        let dot = NSView()
        let title = NSTextField(labelWithString: "")
        let detail = NSTextField(wrappingLabelWithString: "")
        let button = NSButton(title: "", target: nil, action: nil)
    }

    private let header = NSTextField(labelWithString: "Permissions for pane programs")
    private let intro = NSTextField(wrappingLabelWithString:
        "Pane programs run as zetty-holder. Grant it these once and every pane has them, "
        + "across quits and restarts. Each is optional.")
    private let footnote = NSTextField(wrappingLabelWithString: HolderGrant.askedOnFirstUse)
    private var rows: [HolderGrant: Row] = [:]
    private var statuses: [HolderGrant: GrantStatus] = [:]
    /// Grants asked for that stayed missing: macOS prompts only once.
    private var asked: Set<HolderGrant> = []
    private var reading = false
    private var pollUntil = Date.distantPast
    private var observers: [NSObjectProtocol] = []

    init() {
        super.init(frame: .zero)
        orientation = .vertical
        alignment = .leading
        spacing = 6
        translatesAutoresizingMaskIntoConstraints = false
        addArrangedSubview(header)
        addArrangedSubview(intro)
        for grant in HolderGrant.allCases {
            let row = Row()
            rows[grant] = row
            let line = layout(row, grant: grant)
            addArrangedSubview(line)
            // Full width, so each button sits at the section's right edge
            // with the switches above it.
            line.widthAnchor.constraint(equalTo: widthAnchor).isActive = true
        }
        addArrangedSubview(footnote)
        for label in [intro, footnote] {
            label.widthAnchor.constraint(lessThanOrEqualToConstant: 420).isActive = true
        }
        restyle()
        show(HolderGrant.rows(report: nil), unknownBecause: "")
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("not supported") }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        restyle()
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        observers = refreshesWhenShown { [weak self] in self?.refresh() }
    }

    /// Reads the statuses again, off main, and keeps reading every second
    /// for `pollFor` seconds (a grant switched on elsewhere, a server
    /// still starting).
    func refresh(pollFor seconds: TimeInterval = 0) {
        pollUntil = max(pollUntil, Date().addingTimeInterval(seconds))
        // Settings closed (its window stays) or on another page: no holder
        // starts for a screen nobody sees, and a poll ends here.
        guard isOnScreen, !reading else { return }
        guard let socket = socketProvider?() else {
            show(HolderGrant.rows(report: nil), unknownBecause: Self.notRunning)
            return
        }
        reading = true
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var report: [String: Any]?
            var why = ""
            do {
                report = try ServerPermissions.report(socket: socket, timeout: 3)
            } catch is ServerPermissions.Unreachable {
                why = Self.notRunning
            } catch {
                why = "\(error)"
            }
            DispatchQueue.main.async { [why, report] in
                guard let self else { return }
                self.reading = false
                self.show(HolderGrant.rows(report: report), unknownBecause: why)
                if Date() < self.pollUntil {
                    DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in self?.refresh() }
                }
            }
        }
    }

    private func layout(_ row: Row, grant: HolderGrant) -> NSView {
        row.dot.wantsLayer = true
        row.dot.layer?.cornerRadius = 4
        row.dot.translatesAutoresizingMaskIntoConstraints = false
        row.title.stringValue = grant.title
        row.detail.widthAnchor.constraint(lessThanOrEqualToConstant: 330).isActive = true
        row.button.bezelStyle = .rounded
        row.button.controlSize = .small
        row.button.target = self
        row.button.action = #selector(buttonPressed(_:))
        row.button.tag = HolderGrant.allCases.firstIndex(of: grant) ?? 0

        let text = NSStackView(views: [row.title, row.detail])
        text.orientation = .vertical
        text.alignment = .leading
        text.spacing = 2
        let line = NSStackView(views: [row.dot, text, Self.spacer(), row.button])
        line.orientation = .horizontal
        line.alignment = .top
        line.spacing = 8
        NSLayoutConstraint.activate([
            row.dot.widthAnchor.constraint(equalToConstant: 8),
            row.dot.heightAnchor.constraint(equalToConstant: 8),
        ])
        return line
    }

    /// Takes the row's spare width, between the words and the button.
    static func spacer() -> NSView {
        let spacer = NSView()
        spacer.translatesAutoresizingMaskIntoConstraints = false
        spacer.setContentHuggingPriority(.init(1), for: .horizontal)
        spacer.setContentCompressionResistancePriority(.init(1), for: .horizontal)
        return spacer
    }

    private func restyle() {
        let theme = ZTheme.current
        header.font = ZTheme.chromeFont(size: 13, weight: .semibold)
        header.textColor = theme.fgColor
        for label in [intro, footnote] {
            label.font = ZTheme.chromeFont(size: 11)
            label.textColor = theme.fg3Color
        }
        for row in rows.values {
            row.title.font = ZTheme.chromeFont(size: 13, weight: .medium)
            row.title.textColor = theme.fgColor
            row.detail.font = ZTheme.chromeFont(size: 11)
            row.detail.textColor = theme.fg3Color
            row.button.font = ZTheme.chromeFont(size: 11)
        }
        for (grant, status) in statuses { paint(grant, status) }
    }

    nonisolated private static let notRunning = "the server is not running or not answering"

    /// `why` names what kept a status unknown (empty: nothing known yet).
    private func show(_ list: [HolderGrantRow], unknownBecause why: String) {
        for item in list {
            guard let row = rows[item.grant] else { continue }
            statuses[item.grant] = item.status
            paint(item.grant, item.status)
            let state = switch item.status {
            case .granted: "Granted."
            case .missing: "Not granted."
            case .unknown: why.isEmpty ? "Status unknown." : "Status unknown: \(why)."
            }
            row.detail.stringValue = "\(item.grant.why) \(state)"
            if item.status == .granted { asked.remove(item.grant) }
            row.button.title = switch item.grant.action(status: item.status, asked: asked.contains(item.grant)) {
            case .ask: "Ask…"
            case .openSettings: "Open Settings…"
            }
        }
    }

    private func paint(_ grant: HolderGrant, _ status: GrantStatus) {
        let theme = ZTheme.current
        let color = switch status {
        case .granted: theme.greenColor
        case .missing: theme.yellowColor
        case .unknown: theme.fg3Color
        }
        rows[grant]?.dot.layer?.backgroundColor = color.cgColor
    }

    @objc private func buttonPressed(_ sender: NSButton) {
        guard HolderGrant.allCases.indices.contains(sender.tag) else { return }
        let grant = HolderGrant.allCases[sender.tag]
        let status = statuses[grant] ?? .unknown
        if grant.action(status: status, asked: asked.contains(grant)) == .ask, let socket = socketProvider?() {
            // macOS's own prompt, shown for the holder identity once; it
            // offers System Settings itself. Later presses open the pane.
            asked.insert(grant)
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                _ = try? ServerPermissions.request(socket: socket, kind: grant.rawValue, timeout: 10)
                DispatchQueue.main.async { self?.refresh(pollFor: 15) }
            }
            return
        }
        NSWorkspace.shared.open(grant.settingsURL)
        if grant == .fullDisk, statuses[grant] != .granted {
            // No prompt exists for it: the holder is added by hand (drag it
            // into the list, or + and pick it).
            let holder = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/zetty-holder")
            NSWorkspace.shared.activateFileViewerSelecting([holder])
        }
        refresh(pollFor: 15)
    }
}

extension NSView {
    /// In a window that is open, on the page showing: Settings' window
    /// outlives its closing and keeps every page, so `window != nil` and
    /// `isHidden` alone say neither.
    var isOnScreen: Bool { window?.isVisible == true && !isHiddenOrHasHiddenAncestor }

    /// Calls `refresh` when this view's window comes to the front (Settings
    /// opened, or back from System Settings) and when the app does; the
    /// caller removes the observers when the view moves.
    func refreshesWhenShown(_ refresh: @escaping @MainActor @Sendable () -> Void) -> [NSObjectProtocol] {
        guard let window else { return [] }
        let center = NotificationCenter.default
        let run: @Sendable (Notification) -> Void = { _ in MainActor.assumeIsolated { refresh() } }
        return [
            center.addObserver(forName: NSWindow.didBecomeKeyNotification, object: window, queue: .main, using: run),
            center.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main,
                               using: run),
        ]
    }
}
