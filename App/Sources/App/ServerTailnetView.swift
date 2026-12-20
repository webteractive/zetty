import AppKit
import ZettyCore
import ZettyServer

/// Settings' row for the server's own Tailscale device (7m): how it stands,
/// with Sign In… (opens Tailscale's page in the browser) or Sign Out. The
/// device is the server's, `zetty-<this Mac>-server`, apart from the app's
/// own; signing it in or out leaves the app's device alone. Shown only
/// while the server setting is on; every request runs off the main thread.
@MainActor
final class ServerTailnetView: NSStackView {
    /// The server's socket, or nil while there is none.
    var socketProvider: (() -> String?)?

    private let header = NSTextField(labelWithString: "Tailscale device for the server")
    private let intro = NSTextField(wrappingLabelWithString:
        "The server joins your tailnet as a device of its own, apart from this app's. "
        + "Signing it in is optional; the app's own device is not changed.")
    private let dot = NSView()
    private let line = NSTextField(wrappingLabelWithString: "")
    private let button = NSButton(title: "", target: nil, action: nil)
    private var state: String?
    /// Why the node last failed to start, from the server; it decides the
    /// button with `state`.
    private var problem: String?
    /// What a failed Sign In… or Sign Out said: kept on the line through
    /// later polls (`ServerTailnetLine.text`), until the next press or the
    /// device is on Tailscale.
    private var failure: String?
    private var last: (name: String?, address: String?, authURL: String?) = (nil, nil, nil)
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
        button.bezelStyle = .rounded
        button.controlSize = .small
        button.target = self
        button.action = #selector(buttonPressed(_:))
        let row = NSStackView(views: [dot, line, HolderGrantsView.spacer(), button])
        row.orientation = .horizontal
        row.alignment = .centerY
        row.spacing = 8
        addArrangedSubview(header)
        addArrangedSubview(intro)
        addArrangedSubview(row)
        // Full width: the button at the section's right edge, as a switch.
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
    /// browser, a server still starting).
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
        self.problem = problem
        last = (name, address, authURL)
        if state == "Running" { failure = nil }
        var text = ServerTailnetLine.text(state: state, name: name, address: address, authURL: authURL,
                                          problem: problem, failure: failure)
        if failure == nil, let problem, !problem.isEmpty { text += " (\(problem))" }
        line.stringValue = text
        let offered = ServerTailnetLine.button(state: state, problem: problem)
        button.isHidden = offered == nil
        button.title = offered == .signOut ? "Sign Out" : "Sign In…"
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
        button.font = ZTheme.chromeFont(size: 11)
        paint()
    }

    @objc private func buttonPressed(_: NSButton) {
        guard let socket = socketProvider?(),
              let offered = ServerTailnetLine.button(state: state, problem: problem) else { return }
        button.isEnabled = false
        failure = nil
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var problem: String?
            var page: URL?
            var noPage: String?
            do {
                switch offered {
                case .signIn:
                    // Starting the node can take a few seconds.
                    let info = try ServerTailnet.login(socket: socket, timeout: 30)
                    if let link = info.authURL, let url = URL(string: link), url.scheme == "https" {
                        page = url
                    } else {
                        noPage = ServerTailnetLine.signInWithoutPage(state: info.state)
                    }
                case .signOut:
                    _ = try ServerTailnet.logout(socket: socket, timeout: 10)
                }
            } catch {
                problem = "\(error)"
            }
            DispatchQueue.main.async {
                guard let self else { return }
                self.button.isEnabled = true
                if let page { NSWorkspace.shared.open(page) }
                if let noPage { self.failure = noPage }
                if let problem {
                    // Kept through the polls still running from before.
                    self.failure = "Could not \(offered == .signIn ? "sign in" : "sign out"): \(problem)"
                    self.show(self.state, name: self.last.name, address: self.last.address,
                              authURL: self.last.authURL, problem: self.problem)
                } else {
                    self.refresh(pollFor: offered == .signIn ? 120 : 0)
                }
            }
        }
    }
}
