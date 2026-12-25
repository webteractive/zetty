import AppKit
import ZettyCore
import ZettyServer

/// Settings' row, in the server's section, for this Mac's one Zetty device:
/// how it stands. The device is zettyd's, shared with Other Macs, and is
/// signed in and out there, so this row offers no button. Shown only while
/// the server setting is on; every request runs off the main thread.
@MainActor
final class ServerTailnetView: NSStackView {
    /// The server's socket, or nil while there is none.
    var socketProvider: (() -> String?)?

    private let header = NSTextField(labelWithString: "Tailscale device")
    private let intro = NSTextField(wrappingLabelWithString:
        "Your other machines reach this server through this Mac's one Zetty device, "
        + "the one Other Macs signs in.")
    private let dot = NSView()
    private let line = NSTextField(wrappingLabelWithString: "")
    private var state: String?
    private var reading = false
    private var pollUntil = Date.distantPast
    private var observers: [NSObjectProtocol] = []

    init() {
        super.init(frame: .zero)
        orientation = .vertical
        alignment = .leading
        spacing = 6
        translatesAutoresizingMaskIntoConstraints = false
        dot.wantsLayer = true
        dot.layer?.cornerRadius = 4
        dot.translatesAutoresizingMaskIntoConstraints = false
        let row = NSStackView(views: [dot, line, HolderGrantsView.spacer()])
        row.orientation = .horizontal
        row.alignment = .centerY
        row.spacing = 8
        addArrangedSubview(header)
        addArrangedSubview(intro)
        addArrangedSubview(row)
        row.widthAnchor.constraint(equalTo: widthAnchor).isActive = true
        NSLayoutConstraint.activate([
            dot.widthAnchor.constraint(equalToConstant: 8),
            dot.heightAnchor.constraint(equalToConstant: 8),
            intro.widthAnchor.constraint(lessThanOrEqualToConstant: 420),
            line.widthAnchor.constraint(lessThanOrEqualToConstant: 330),
        ])
        show(nil, name: nil, address: nil, authURL: nil, problem: nil)
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("not supported") }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        restyle()
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        observers = refreshesWhenShown { [weak self] in self?.refresh() }
    }

    /// Reads the device's state again, off main, and keeps reading every
    /// two seconds for `pollFor` seconds (a sign-in finishing in the
    /// browser under Other Macs, a server still starting).
    func refresh(pollFor seconds: TimeInterval = 0) {
        pollUntil = max(pollUntil, Date().addingTimeInterval(seconds))
        // Settings closed (its window stays) or on another page: the poll
        // after a sign-in ends here, and picks up when Sessions shows again.
        guard isOnScreen, !reading else { return }
        guard let socket = socketProvider?() else {
            show(nil, name: nil, address: nil, authURL: nil, problem: nil)
            return
        }
        reading = true
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let info = try? ServerTailnet.status(socket: socket, timeout: 3)
            DispatchQueue.main.async {
                guard let self else { return }
                self.reading = false
                self.show(info?.state, name: info?.name, address: info?.address, authURL: info?.authURL,
                          problem: info?.error)
                if Date() < self.pollUntil, info?.isRunning != true {
                    DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in self?.refresh() }
                }
            }
        }
    }

    private func show(_ state: String?, name: String?, address: String?, authURL: String?, problem: String?) {
        self.state = state
        var text = ServerTailnetLine.text(state: state, name: name, address: address, authURL: authURL,
                                          problem: problem)
        if let problem, !problem.isEmpty { text += " (\(problem))" }
        line.stringValue = text
        paint()
    }

    private func paint() {
        let theme = ZTheme.current
        dot.layer?.backgroundColor = (state == "Running" ? theme.greenColor : theme.fg3Color).cgColor
    }

    private func restyle() {
        let theme = ZTheme.current
        header.font = ZTheme.chromeFont(size: 13, weight: .semibold)
        header.textColor = theme.fgColor
        intro.font = ZTheme.chromeFont(size: 11)
        intro.textColor = theme.fg3Color
        line.font = ZTheme.chromeFont(size: 12)
        line.textColor = theme.fgColor
        paint()
    }
}
