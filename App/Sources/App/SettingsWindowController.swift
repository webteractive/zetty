import AppKit
import ServiceManagement
import ZettyGhostty

/// The themed Settings window: every key in Zetty's config has a control
/// here, except `free-background-panes-after`, whose feature is disabled.
/// Repeated-line keys (`bind`/`copy-bind`, ghostty directives) are edited as
/// text and applied explicitly.
final class SettingsWindowController: NSWindowController, NSWindowDelegate {

    /// The Settings pages, in sidebar order. Single source of truth: the
    /// sidebar is built from these and every jump names one, so a renamed page
    /// can't leave a caller pointing at a label that no longer exists —
    /// `selectTab` would have silently done nothing.
    enum Tab: String, CaseIterable {
        case general = "General"
        case appearance = "Appearance"
        case sessions = "Sessions"
        case files = "Files"
        case keys = "Keys"
        case terminal = "Terminal"
        case agents = "Agents"
        case accounts = "Accounts"
        case remote = "Remote"

        /// The SF Symbols tried in turn for the page's sidebar icon: the
        /// first one this macOS has wins.
        var symbols: [String] {
            switch self {
            case .general: return ["gearshape"]
            case .appearance: return ["paintpalette"]
            case .sessions: return ["rectangle.stack"]
            case .files: return ["folder"]
            case .keys: return ["keyboard"]
            case .terminal: return ["terminal"]
            case .agents: return ["sparkles"]
            case .accounts: return ["person.2"]
            case .remote: return ["desktopcomputer.and.macbook", "desktopcomputer"]
            }
        }

        /// The project palette hue that fills the icon's square. Sky is used
        /// twice (nine pages, eight hues), never on neighbouring rows.
        var hue: String {
            switch self {
            case .general: return "steel"
            case .appearance: return "pink"
            case .sessions: return "sky"
            case .files: return "sand"
            case .keys: return "mauve"
            case .terminal: return "moss"
            case .agents: return "orange"
            case .accounts: return "teal"
            case .remote: return "sky"
            }
        }
    }

    private let installer: HookInstaller
    private var switches: [(harness: Harness, control: NSSwitch)] = []
    private let configURL = ConfigFileLocation.url()

    /// Every live surface ID (for orphaned-session diffing).
    private let liveSurfaceIDs: () -> [UUID]

    /// Detected text-capable apps backing the editor dropdown (parallel to its
    /// items after the leading "System Default").
    private let editorPopup = NSPopUpButton()
    private var editorApps: [URL] = []

    // Notification controls.
    private let notifySoundSwitch = NSSwitch()
    private let notifyBadgeSwitch = NSSwitch()
    private let notifySystemSwitch = NSSwitch()
    private let claudeModSwitch = NSSwitch()
    private let claudeToolsSwitch = NSSwitch()

    // Command Line section controls.
    private let cliStatusLabel = NSTextField(labelWithString: "")
    private let cliInstallButton = NSButton(title: "Install CLI", target: nil, action: nil)

    // General: Home directory + updates.
    private let homePathLabel = NSTextField(labelWithString: "")
    private let homeDefaultButton = NSButton(title: "Default", target: nil, action: nil)
    private let checkUpdatesSwitch = NSSwitch()

    // Other Macs (zetty-serve / zetty-remote-machines).
    private let serveRemoteSwitch = NSSwitch()
    private let showRemoteSwitch = NSSwitch()
    private let tailscaleStatusLabel = NSTextField(wrappingLabelWithString: "")
    /// Why the app's old Tailscale sign-in didn't move to zettyd this
    /// launch (it is tried again next launch); hidden otherwise.
    private let adoptionNoteLabel = NSTextField(wrappingLabelWithString: "")
    private let deviceNameField = NSTextField(string: "")
    private lazy var signInButton = NSButton(title: "Sign In…", target: self, action: #selector(signInToTailscale(_:)))
    private lazy var signOutButton = NSButton(title: "Sign Out", target: self, action: #selector(signOutOfTailscale(_:)))
    /// Shown only after a failed start (a refused Keychain read, a bridge error).
    private lazy var tryAgainButton = NSButton(title: "Try Again", target: self, action: #selector(retryTailscale(_:)))
    private lazy var signInCodeButton = NSButton(title: "Show QR Code…", target: self,
                                                 action: #selector(showSignInCode(_:)))

    // Sessions section controls.
    private let preserveSwitch = NSSwitch()
    private let restoreScrollbackSwitch = NSSwitch()
    private let restartRecoverySwitch = NSSwitch()
    private let zmxAutoMigrateSwitch = NSSwitch()
    private let serverSwitch = NSSwitch()
    /// The bundled server's service state (`zetty-server`), hidden while empty.
    private lazy var serverStatusCaption = caption("")
    /// The holder identity's grants, shown while `zetty-server` is on.
    private let holderGrants = HolderGrantsView()
    private let serverTailnet = ServerTailnetView()
    /// `zetty-server-ssh-hosts` (7p): SSH servers to list in the sidebar,
    /// shown while `zetty-server` is on.
    private let sshHostsField = NSTextField(string: "")
    private var sshHostsRow: NSView?
    private var sshHostsCaption: NSView?
    private let hibernatePopup = NSPopUpButton()
    private let handoffsSwitch = NSSwitch()
    private let sidebarHibernatingSwitch = NSSwitch()

    /// `hibernate-after` choices offered by the dropdown, in seconds (0 = off).
    /// A hand-written value outside the list still shows, as its own item.
    private static let hibernatePresets: [TimeInterval] = [0, 900, 1800, 3600, 7200, 14400, 28800]

    // Files tab: file tree + viewer.
    private let showHiddenSwitch = NSSwitch()
    private let respectGitignoreSwitch = NSSwitch()
    private let treeIgnoreField = NSTextField()
    private let treeWidthField = NSTextField()
    private let highlightField = NSTextField()
    private let viewerMaxField = NSTextField()

    // Keys tab: prefix layer.
    private let prefixField = NSTextField()
    private let tmuxPassthroughSwitch = NSSwitch()
    private let bindingsTextView = NSTextView()
    private let bindingsStatus = NSTextField(wrappingLabelWithString: "")

    // Terminal tab: forwarded ghostty directives.
    private let ghosttyTextView = NSTextView()
    private let ghosttyStatus = NSTextField(wrappingLabelWithString: "")

    /// What each text editor last loaded from disk. A refresh replaces an
    /// editor's text only while it still matches — unapplied typing survives
    /// a tab switch.
    private var loadedBindingsText = ""
    private var loadedGhosttyText = ""

    /// Text typed into the bindings or Ghostty editor and not applied:
    /// `zetty config` leaves those keys alone until it is applied or reverted.
    var unappliedEditorText: (bindings: Bool, ghostty: Bool) {
        (bindingsTextView.string != loadedBindingsText, ghosttyTextView.string != loadedGhosttyText)
    }
    private let loginItemSwitch = NSSwitch()
    private let loginItemNote = NSTextField(wrappingLabelWithString:
        "Registers this copy of Zetty as a login item. Turn it on from the copy in /Applications — "
        + "a build folder's copy would be the one that launches.")
    private let sessionStatusLabel = NSTextField(labelWithString: "")
    private let orphanButton = NSButton(title: "", target: nil, action: nil)
    private var orphanSessions: [String] = []

    // Appearance section controls.
    private let appearancePopup = NSPopUpButton()
    private let darkThemePopup = NSPopUpButton()
    private let lightThemePopup = NSPopUpButton()
    private let sidebarPositionPopup = NSPopUpButton()
    private let sessionsViewPopup = NSPopUpButton()
    private let tileManagerViewPopup = NSPopUpButton()
    private let fontPopup = NSPopUpButton()
    private let fontSizeField = NSTextField()
    private let fontSizeStepper = NSStepper()

    /// Dropdown item 0 — clears the font-family directive (terminal + chrome
    /// fall back to their defaults, both JetBrains Mono).
    private static let defaultFontItem = "Default (JetBrains Mono)"

    /// Coding fonts that resolve but can hide from NSFontManager's family list
    /// (notably SF Mono) — merged into the monospace scan when installed.
    private static let curatedFontFamilies = [
        "SF Mono", "Menlo", "Monaco", "JetBrains Mono", "Fira Code", "Hack",
        "Source Code Pro", "IBM Plex Mono", "Cascadia Code", "Iosevka", "Geist Mono",
    ]

    /// Font size bounds offered by the stepper (ghostty accepts a float).
    private static let fontSizeRange: ClosedRange<Double> = 8...32

    /// Called when the user picks an appearance mode (owner applies + persists).
    var onSetAppearance: ((AppearanceMode) -> Void)?

    /// Called when the user picks a color scheme (owner applies + persists).
    var onSelectTheme: ((ZColorScheme) -> Void)?

    /// Called when the user picks a sidebar position (owner applies + persists).
    var onSetSidebarPosition: ((SidebarPosition) -> Void)?

    /// Called when the user picks a font family; `nil` → back to default
    /// (owner applies + persists).
    var onSetFontFamily: ((String?) -> Void)?

    /// Called when the user changes the font size; `nil` → back to default
    /// (owner applies + persists).
    var onSetFontSize: ((Float?) -> Void)?

    /// The config core's snapshot (the app's), or nil while it is not open.
    var configSnapshotProvider: (() -> ConfigSnapshot?)?

    /// Saves values through the config core; the app applies the reply.
    /// The callback gets the refusal, or nil once saved.
    var onSetValues: (([(key: String, value: String)], @escaping @MainActor @Sendable (String?) -> Void) -> Void)?

    /// Changes the config as a whole (the key lines, the Ghostty lines, a
    /// value back to none), checked by the app before it is committed.
    var onChangeConfig: ((String, @escaping @Sendable (inout AppConfig) -> Void,
                          @escaping @MainActor @Sendable (String?) -> Void) -> Void)?

    /// Asks the config core a pure question (the Ghostty editor's lines).
    var pureConfig: ((ConfigRequest) -> ConfigReply?)?

    /// Has the config core write the starter file (one is missing), so
    /// "Open Config File" has something to open.
    var seedConfigFile: (() -> Void)?

    /// Called with a directory picked for the Home project (the owner writes
    /// `zetty-home-path` and re-roots Home); the account's home means default.
    var onSetHomeDirectory: ((String) -> Void)?

    /// Called when the user picks where Sessions / the tile manager appear
    /// (the owner moves an open one and persists).
    var onSetSessionsView: ((SessionsViewMode) -> Void)?
    var onSetTileManagerView: ((SessionsViewMode) -> Void)?

    // MARK: Accounts

    /// Every configured agent account, newest state (owner holds the store).
    var accountsProvider: (() -> [AgentAccount])?

    /// Create an account: make its directory and seed it, opening a sign-in
    /// pane only when the sheet's "Create & Sign In" was used.
    var onAddAccount: ((AgentAccount, Set<String>, _ signIn: Bool) -> Void)?

    /// Forget an account. The directory is deliberately left on disk.
    var onRemoveAccount: ((AgentAccount) -> Void)?

    /// Open a sign-in pane for an existing account.
    var onSignInAccount: ((AgentAccount) -> Void)?

    /// Re-probe every account's identity, then call back on the main thread.
    var onCheckAccounts: ((@escaping () -> Void) -> Void)?

    /// The Claude status-hook toggle changed; mirror it into every account.
    var onHooksChanged: (() -> Void)?

    /// Zetty's own Tailscale node, read on main.
    var tailnetStateProvider: (() -> TailnetState)?
    /// The bundled server's last status line (`ServerServiceRunner`).
    var serverStatusProvider: (() -> String)?
    /// The bundled server's socket, for the grants it reports and its
    /// Tailscale device.
    var serverSocketProvider: (() -> String?)? {
        get { holderGrants.socketProvider }
        set {
            holderGrants.socketProvider = newValue
            serverTailnet.socketProvider = newValue
        }
    }
    /// The device name now (`zetty-…`).
    var deviceNameProvider: (() -> String)?
    var onSignIn: (() -> Void)?
    var onSignOut: (() -> Void)?
    var onTryAgain: (() -> Void)?
    /// Show QR Code…: asks Tailscale for a page and shows it as a QR code.
    var onShowSignInCode: (() -> Void)?
    /// A new device name typed in Settings; answers the name it became.
    var onRename: ((String) -> String)?

    private let accountsTable = NSTableView()
    private var accountRows: [AgentAccount] = []
    private let accountsStatusLabel = NSTextField(labelWithString: "")
    private let addAccountButton = NSButton(title: "Add Account…", target: nil, action: nil)
    private let signInAccountButton = NSButton(title: "Sign In", target: nil, action: nil)
    private let checkAccountsButton = NSButton(title: "Check", target: nil, action: nil)
    private let removeAccountButton = NSButton(title: "Remove…", target: nil, action: nil)

    init(installer: HookInstaller, liveSurfaceIDs: @escaping () -> [UUID] = { [] }) {
        self.installer = installer
        self.liveSurfaceIDs = liveSurfaceIDs
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 820, height: 560),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        window.title = "Settings"
        window.isReleasedWhenClosed = false
        window.appearance = ZTheme.current.appearance
        window.backgroundColor = ZTheme.current.bg1Color
        // In front of Zetty's windows while Zetty is active, never over other
        // apps', and never modal: panes stay usable underneath.
        window.level = .floating
        window.hidesOnDeactivate = true
        window.collectionBehavior.insert(.fullScreenAuxiliary)
        super.init(window: window)
        window.delegate = self
        window.contentView = buildContent()
        window.center()
        observeOtherWindowsSheets()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// Refreshes toggle states + the editor selection from disk each time the
    /// window is shown.
    func refresh() {
        for (harness, control) in switches {
            control.state = installer.isInstalled(harness) ? .on : .off
        }
        if editorPopup.numberOfItems > 0 { populateEditorPopup() }
        refreshAppearance()
        refreshCLI()
        refreshSessions()
        refreshConfigControls()
        refreshAccounts()
    }

    // MARK: - Content

    /// The page on show; kept across a rebuild.
    private var selectedTab: Tab = .general
    /// Each page's scrolling view and sidebar row, built with the content.
    private var pages: [Tab: NSView] = [:]
    private var sidebarRows: [Tab: SettingsSidebarRow] = [:]

    /// The chrome font this window's content was built with. Font commits skip
    /// the mid-interaction rebuild (it flickers and drops focus), so the window
    /// re-fonts here on its next presentation instead.
    private var builtFontStamp = ""
    private static var fontStamp: String { "\(ZTheme.fontFamily ?? "")|\(ZTheme.fontScale)" }

    override func showWindow(_ sender: Any?) {
        if builtFontStamp != Self.fontStamp { rebuildAfterThemeChange() }
        super.showWindow(sender)
    }

    static let sidebarWidth: CGFloat = 188

    /// A System Settings layout: the pages listed down a `bg0` sidebar, the
    /// selected one on `bg1` beside it.
    private func buildContent() -> NSView {
        let theme = ZTheme.current
        let root = NSView()
        root.wantsLayer = true
        root.layer?.backgroundColor = theme.bg1Color.cgColor
        builtFontStamp = Self.fontStamp

        let sidebar = NSView()
        sidebar.wantsLayer = true
        sidebar.layer?.backgroundColor = theme.bg0Color.cgColor
        sidebar.translatesAutoresizingMaskIntoConstraints = false
        let divider = NSView()
        divider.wantsLayer = true
        divider.layer?.backgroundColor = theme.borderColor.cgColor
        divider.translatesAutoresizingMaskIntoConstraints = false

        let list = NSStackView()
        list.orientation = .vertical
        list.alignment = .leading
        list.spacing = 2
        list.translatesAutoresizingMaskIntoConstraints = false
        sidebar.addSubview(list)
        sidebar.addSubview(divider)

        let pageArea = NSView()
        pageArea.translatesAutoresizingMaskIntoConstraints = false
        root.addSubview(sidebar)
        root.addSubview(pageArea)

        pages.removeAll()
        sidebarRows.removeAll()
        for tab in Tab.allCases {
            let row = SettingsSidebarRow(tab: tab) { [weak self] in self?.selectTab(tab) }
            list.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: list.widthAnchor).isActive = true
            sidebarRows[tab] = row

            let page = pageView(content(for: tab))
            page.translatesAutoresizingMaskIntoConstraints = false
            page.isHidden = true
            pageArea.addSubview(page)
            NSLayoutConstraint.activate([
                page.topAnchor.constraint(equalTo: pageArea.topAnchor),
                page.bottomAnchor.constraint(equalTo: pageArea.bottomAnchor),
                page.leadingAnchor.constraint(equalTo: pageArea.leadingAnchor),
                page.trailingAnchor.constraint(equalTo: pageArea.trailingAnchor),
            ])
            pages[tab] = page
        }

        NSLayoutConstraint.activate([
            sidebar.topAnchor.constraint(equalTo: root.topAnchor),
            sidebar.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            sidebar.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            sidebar.widthAnchor.constraint(equalToConstant: Self.sidebarWidth),
            divider.topAnchor.constraint(equalTo: sidebar.topAnchor),
            divider.bottomAnchor.constraint(equalTo: sidebar.bottomAnchor),
            divider.trailingAnchor.constraint(equalTo: sidebar.trailingAnchor),
            divider.widthAnchor.constraint(equalToConstant: 1),
            // Room above the list for a search field, should one be added.
            list.topAnchor.constraint(equalTo: sidebar.topAnchor, constant: 12),
            list.leadingAnchor.constraint(equalTo: sidebar.leadingAnchor, constant: 10),
            list.trailingAnchor.constraint(equalTo: divider.leadingAnchor, constant: -10),
            pageArea.topAnchor.constraint(equalTo: root.topAnchor),
            pageArea.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            pageArea.leadingAnchor.constraint(equalTo: sidebar.trailingAnchor),
            pageArea.trailingAnchor.constraint(equalTo: root.trailingAnchor),
        ])
        showPage(selectedTab)
        refresh()
        return root
    }

    private func content(for tab: Tab) -> NSView {
        switch tab {
        case .general: return buildGeneralTab()
        case .appearance: return buildAppearanceTab()
        case .sessions: return buildSessionsTab()
        case .files: return buildFilesTab()
        case .keys: return buildKeysTab()
        case .terminal: return buildTerminalTab()
        case .agents: return buildAgentsTab()
        case .accounts: return buildAccountsTab()
        case .remote: return buildRemoteTab()
        }
    }

    /// Each page scrolls: the window is a fixed size, and a page taller than
    /// it (Agents, Sessions) would otherwise be cut off at the bottom.
    private func pageView(_ content: NSView) -> NSView {
        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        content.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(content)

        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.documentView = document
        NSLayoutConstraint.activate([
            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor),
            content.topAnchor.constraint(equalTo: document.topAnchor, constant: 20),
            content.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 24),
            content.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -24),
            content.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -20),
        ])
        return scroll
    }

    /// Shows one page and marks its row. The Appearance font controls and the
    /// Terminal page show the same directives, so every switch re-reads the
    /// file: an edit in one must show in the other.
    private func showPage(_ tab: Tab) {
        selectedTab = tab
        for (each, page) in pages { page.isHidden = each != tab }
        for (each, row) in sidebarRows { row.isSelected = each == tab }
        refreshAppearance()
        refreshConfigControls()
    }

    private func sectionStack() -> NSStackView {
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 10
        return stack
    }

    private func addFullWidth(_ row: NSView, to stack: NSStackView) {
        stack.addArrangedSubview(row)
        row.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
    }

    // MARK: Tabs

    /// General: config file + editor and CLI install.
    private func buildGeneralTab() -> NSView {
        let stack = sectionStack()

        stack.addArrangedSubview(sectionHeader("Configuration"))
        stack.addArrangedSubview(caption(abbreviatedConfigPath()))
        stack.addArrangedSubview(caption(
            "Every setting in this window is saved to this file. Keys Zetty doesn't own are "
            + "forwarded to the terminal (see the Terminal page), so an existing ghostty config "
            + "can be pasted straight in. Reload anytime with ⇧⌘,."
        ))

        // Editor row: a dropdown of detected text editors + the open button.
        editorPopup.target = self
        editorPopup.action = #selector(editorPicked(_:))
        editorPopup.translatesAutoresizingMaskIntoConstraints = false
        let openButton = NSButton(title: "Open in Editor", target: self, action: #selector(openConfig(_:)))
        openButton.bezelStyle = .rounded
        openButton.translatesAutoresizingMaskIntoConstraints = false
        let editorRow = NSStackView(views: [editorPopup, openButton])
        editorRow.orientation = .horizontal
        editorRow.spacing = 8
        stack.addArrangedSubview(editorRow)
        populateEditorPopup()

        stack.addArrangedSubview(spacer())
        stack.addArrangedSubview(sectionHeader("Home"))
        homePathLabel.font = ZTheme.chromeFont(size: 12)
        homePathLabel.textColor = ZTheme.current.fgColor
        homePathLabel.lineBreakMode = .byTruncatingMiddle
        homePathLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let chooseHome = NSButton(title: "Choose…", target: self, action: #selector(chooseHomeDirectory(_:)))
        chooseHome.bezelStyle = .rounded
        homeDefaultButton.bezelStyle = .rounded
        homeDefaultButton.target = self
        homeDefaultButton.action = #selector(resetHomeDirectory(_:))
        let homeRow = NSStackView(views: [homePathLabel, NSView(), homeDefaultButton, chooseHome])
        homeRow.orientation = .horizontal
        homeRow.spacing = 8
        addFullWidth(homeRow, to: stack)
        stack.addArrangedSubview(caption(
            "Where the Home project's new tabs and panes open. Open shells keep their directory."
        ))

        stack.addArrangedSubview(spacer())
        stack.addArrangedSubview(sectionHeader("Updates"))
        checkUpdatesSwitch.target = self
        checkUpdatesSwitch.action = #selector(checkUpdatesToggled(_:))
        addFullWidth(switchRow("Check for updates automatically", control: checkUpdatesSwitch), to: stack)
        stack.addArrangedSubview(caption(
            "Checks GitHub every 6 hours and shows a pill when a release is out. "
            + "Check for Updates… in the Zetty menu works either way."
        ))

        stack.addArrangedSubview(spacer())
        stack.addArrangedSubview(sectionHeader("Command Line"))
        stack.addArrangedSubview(caption(
            "The zetty CLI drives the app from any terminal or agent: status, "
            + "send keys, open/close/split tabs, capture pane output. "
            + "Installs a symlink at ~/.local/bin/zetty."
        ))
        cliStatusLabel.font = ZTheme.chromeFont(size: 11)
        cliStatusLabel.textColor = ZTheme.current.fg3Color
        stack.addArrangedSubview(cliStatusLabel)
        cliInstallButton.bezelStyle = .rounded
        cliInstallButton.target = self
        cliInstallButton.action = #selector(installCLI(_:))
        stack.addArrangedSubview(cliInstallButton)

        return stack
    }

    /// Remote: serving and showing other Macs, and Zetty's own Tailscale
    /// device (sign-in, QR code, name).
    private func buildRemoteTab() -> NSView {
        let stack = sectionStack()
        stack.addArrangedSubview(sectionHeader("Other Macs"))
        serveRemoteSwitch.target = self
        serveRemoteSwitch.action = #selector(serveRemoteToggled(_:))
        addFullWidth(switchRow("Let other Macs connect", control: serveRemoteSwitch), to: stack)
        stack.addArrangedSubview(caption(
            "Your other Macs running Zetty, signed in to Tailscale as you, can see this Mac's "
            + "projects and type in its panes. Only over Tailscale."
        ))
        showRemoteSwitch.target = self
        showRemoteSwitch.action = #selector(showRemoteToggled(_:))
        addFullWidth(switchRow("Show other Macs in the sidebar", control: showRemoteSwitch), to: stack)
        stack.addArrangedSubview(caption(
            "Lists the projects of every Mac that lets you connect, below this Mac's own."
        ))
        tailscaleStatusLabel.font = ZTheme.chromeFont(size: 11)
        tailscaleStatusLabel.textColor = ZTheme.current.fg3Color
        addFullWidth(tailscaleStatusLabel, to: stack)

        let deviceLabel = NSTextField(labelWithString: "Device name")
        deviceLabel.font = ZTheme.chromeFont(size: 13, weight: .medium)
        deviceLabel.textColor = ZTheme.current.fgColor
        let prefixLabel = NSTextField(labelWithString: ZettyDeviceName.prefix)
        prefixLabel.font = ZTheme.chromeFont(size: 13)
        prefixLabel.textColor = ZTheme.current.fg3Color
        deviceNameField.font = ZTheme.chromeFont(size: 13)
        deviceNameField.target = self
        deviceNameField.action = #selector(deviceNameEntered(_:))
        deviceNameField.widthAnchor.constraint(greaterThanOrEqualToConstant: 140).isActive = true
        signInButton.bezelStyle = .rounded
        signOutButton.bezelStyle = .rounded
        signInCodeButton.bezelStyle = .rounded
        tryAgainButton.bezelStyle = .rounded
        tryAgainButton.isHidden = true
        let deviceRow = NSStackView(views: [deviceLabel, prefixLabel, deviceNameField, NSView(),
                                            tryAgainButton, signInButton, signInCodeButton, signOutButton])
        deviceRow.orientation = .horizontal
        deviceRow.spacing = 6
        addFullWidth(deviceRow, to: stack)
        adoptionNoteLabel.font = ZTheme.chromeFont(size: 11)
        adoptionNoteLabel.textColor = ZTheme.current.fg3Color
        adoptionNoteLabel.isHidden = true
        addFullWidth(adoptionNoteLabel, to: stack)
        stack.addArrangedSubview(caption(
            "Each Mac joins your tailnet as one Zetty device, held by Zetty's server, "
            + "so the Tailscale app isn't needed. Sign in once on each Mac with the same Tailscale account. Only devices named "
            + "zetty-… on your account can connect, never your Macs' own Tailscale devices. "
            + "Signing in a Mac over screen sharing? Show QR Code… lets you approve it on your phone, "
            + "and over SSH, zetty remote sign-in prints the page and its code."
        ))
        showDeviceName()


        return stack
    }

    /// Appearance: mode + per-axis theme pickers.
    private func buildAppearanceTab() -> NSView {
        let stack = sectionStack()
        appearancePopup.removeAllItems()
        appearancePopup.addItems(withTitles: AppearanceMode.allCases.map { $0.rawValue.capitalized })
        appearancePopup.target = self
        appearancePopup.action = #selector(appearancePicked(_:))
        darkThemePopup.removeAllItems()
        darkThemePopup.addItems(withTitles: ZColorScheme.darkSchemes.map(\.displayName))
        darkThemePopup.target = self
        darkThemePopup.action = #selector(darkThemePicked(_:))
        lightThemePopup.removeAllItems()
        lightThemePopup.addItems(withTitles: ZColorScheme.lightSchemes.map(\.displayName))
        lightThemePopup.target = self
        lightThemePopup.action = #selector(lightThemePicked(_:))
        stack.addArrangedSubview(caption(
            "System follows macOS and switches between the dark and light theme live; "
            + "Dark/Light pin one axis."
        ))
        sidebarPositionPopup.removeAllItems()
        sidebarPositionPopup.addItems(withTitles: SidebarPosition.allCases.map { $0.rawValue.capitalized })
        sidebarPositionPopup.target = self
        sidebarPositionPopup.action = #selector(sidebarPositionPicked(_:))
        for (popup, action) in [
            (sessionsViewPopup, #selector(sessionsViewPicked(_:))),
            (tileManagerViewPopup, #selector(tileManagerViewPicked(_:))),
        ] {
            popup.removeAllItems()
            popup.addItems(withTitles: SessionsViewMode.allCases.map(Self.viewModeTitle))
            popup.target = self
            popup.action = action
        }
        for (title, popup) in [
            ("Appearance", appearancePopup),
            ("Dark theme", darkThemePopup),
            ("Light theme", lightThemePopup),
            ("Sidebar position", sidebarPositionPopup),
            ("Sessions view", sessionsViewPopup),
            ("Tile manager", tileManagerViewPopup),
        ] {
            addFullWidth(popupRow(title, popup: popup), to: stack)
        }
        stack.addArrangedSubview(caption(
            "Sessions and the tile manager open docked at the bottom of the window, "
            + "or in a window of their own. Their detach and dock buttons switch this too."
        ))

        fontPopup.removeAllItems()
        fontPopup.addItem(withTitle: Self.defaultFontItem)
        fontPopup.addItems(withTitles: monospaceFamilies())
        fontPopup.target = self
        fontPopup.action = #selector(fontPicked(_:))
        addFullWidth(popupRow("Font", popup: fontPopup), to: stack)

        fontSizeField.alignment = .right
        fontSizeField.placeholderString = "13"
        fontSizeField.delegate = self   // commit on focus loss, not just Enter
        fontSizeField.target = self
        fontSizeField.action = #selector(fontSizeTyped(_:))
        fontSizeStepper.minValue = Self.fontSizeRange.lowerBound
        fontSizeStepper.maxValue = Self.fontSizeRange.upperBound
        fontSizeStepper.increment = 1
        fontSizeStepper.valueWraps = false
        fontSizeStepper.target = self
        fontSizeStepper.action = #selector(fontSizeStepped(_:))
        let sizeGroup = NSStackView(views: [fontSizeField, fontSizeStepper])
        sizeGroup.orientation = .horizontal
        sizeGroup.spacing = 4
        fontSizeField.widthAnchor.constraint(equalToConstant: 56).isActive = true
        addFullWidth(controlRow("Font size", control: sizeGroup, width: 0), to: stack)
        stack.addArrangedSubview(caption(
            "Applies to the terminal and Zetty's chrome together. "
            + "Blank size means the default (13)."
        ))
        return stack
    }

    /// Installed monospace families for the font dropdown: every fixed-pitch
    /// family NSFontManager reports, plus curated coding fonts that resolve but
    /// hide from the family list (e.g. SF Mono). Sorted; hidden "." families
    /// excluded. Computed once — the list only changes when fonts are installed.
    private static let installedMonospaceFamilies: [String] = {
        let manager = NSFontManager.shared
        var families = Set<String>()
        for family in manager.availableFontFamilies where !family.hasPrefix(".") {
            guard let font = manager.font(withFamily: family, traits: [], weight: 5, size: 13),
                  font.isFixedPitch else { continue }
            families.insert(family)
        }
        for family in curatedFontFamilies
        where manager.font(withFamily: family, traits: [], weight: 5, size: 13) != nil {
            families.insert(family)
        }
        return families.sorted()
    }()

    private func monospaceFamilies() -> [String] { Self.installedMonospaceFamilies }

    /// Sessions: zmx-backed preservation + orphan cleanup.
    private func buildSessionsTab() -> NSView {
        let stack = sectionStack()
        stack.addArrangedSubview(caption(
            "Keep terminal sessions running when Zetty quits, and reattach them on relaunch. Powered by zmx.",
            link: "zmx", url: "https://github.com/neurosnap/zmx"
        ))
        preserveSwitch.target = self
        preserveSwitch.action = #selector(preserveToggled(_:))
        addFullWidth(switchRow("Preserve sessions", control: preserveSwitch), to: stack)

        sessionStatusLabel.font = ZTheme.chromeFont(size: 11)
        sessionStatusLabel.textColor = ZTheme.current.fg3Color
        stack.addArrangedSubview(sessionStatusLabel)
        orphanButton.bezelStyle = .rounded
        orphanButton.target = self
        orphanButton.action = #selector(killOrphans(_:))
        orphanButton.isHidden = true
        stack.addArrangedSubview(orphanButton)

        restoreScrollbackSwitch.target = self
        restoreScrollbackSwitch.action = #selector(restoreScrollbackToggled(_:))
        addFullWidth(switchRow("Restore scrollback on relaunch", control: restoreScrollbackSwitch), to: stack)
        restartRecoverySwitch.target = self
        restartRecoverySwitch.action = #selector(restartRecoveryToggled(_:))
        addFullWidth(switchRow("Recover after a restart or power loss", control: restartRecoverySwitch), to: stack)
        stack.addArrangedSubview(caption(
            "Both need preserved sessions. Recovery replays each pane's last screen after a "
            + "restart, shutdown, logout or power cut, and resumes the Claude or Codex session it "
            + "was running. After a power cut, Zetty needs Launch at login to come back by itself."
        ))
        zmxAutoMigrateSwitch.target = self
        zmxAutoMigrateSwitch.action = #selector(zmxAutoMigrateToggled(_:))
        addFullWidth(switchRow("Move panes to the bundled zmx", control: zmxAutoMigrateSwitch), to: stack)
        stack.addArrangedSubview(caption(
            "After a Zetty update, a pane still on an older zmx is moved onto the bundled one once "
            + "it is idle, with its screen, directory and agent conversation. zetty zmx migrate moves one now."
        ))
        serverSwitch.target = self
        serverSwitch.action = #selector(serverToggled(_:))
        addFullWidth(switchRow("Run Zetty's own session server (preview)", control: serverSwitch), to: stack)
        stack.addArrangedSubview(caption(
            "Starts Zetty's new session server in the background, as your login item. "
            + "Panes still use zmx unless a project turns on Server Panes in its settings."
        ))
        stack.addArrangedSubview(serverStatusCaption)
        addFullWidth(holderGrants, to: stack)
        addFullWidth(serverTailnet, to: stack)
        let sshLabel = NSTextField(labelWithString: "SSH servers")
        sshLabel.font = ZTheme.chromeFont(size: 13, weight: .medium)
        sshLabel.textColor = ZTheme.current.fgColor
        sshHostsField.font = ZTheme.chromeFont(size: 13)
        sshHostsField.placeholderString = "web1, me@box"
        sshHostsField.target = self
        sshHostsField.action = #selector(sshHostsEntered(_:))
        // Saved on leaving the field too, not only on Return.
        sshHostsField.cell?.sendsActionOnEndEditing = true
        sshHostsField.widthAnchor.constraint(greaterThanOrEqualToConstant: 220).isActive = true
        let sshRow = NSStackView(views: [sshLabel, sshHostsField, NSView()])
        sshRow.orientation = .horizontal
        sshRow.spacing = 6
        addFullWidth(sshRow, to: stack)
        let sshCaption = caption(
            "Zetty servers on other machines to list in the sidebar, reached over SSH: comma-separated "
            + "names or user@host from your ssh config. Each must log in without a prompt (a key in "
            + "ssh-agent) and have the Zetty server installed with install.sh."
        )
        stack.addArrangedSubview(sshCaption)
        sshHostsRow = sshRow
        sshHostsCaption = sshCaption

        stack.addArrangedSubview(spacer())
        stack.addArrangedSubview(sectionHeader("Hibernation"))
        hibernatePopup.target = self
        hibernatePopup.action = #selector(hibernateAfterPicked(_:))
        addFullWidth(popupRow("Hibernate idle projects after", popup: hibernatePopup), to: stack)
        stack.addArrangedSubview(caption(
            "A project that has been idle and quiet this long is hibernated: its sessions end, "
            + "and waking it opens fresh shells. Project Settings can opt a project out."
        ))

        // Handoffs only exist for panes with a preserved session.
        handoffsSwitch.target = self
        handoffsSwitch.action = #selector(handoffsToggled(_:))
        addFullWidth(switchRow("Write a handoff when hibernating", control: handoffsSwitch), to: stack)
        stack.addArrangedSubview(caption(
            "Each Claude or Codex pane compacts its conversation into a handoff before its project is hibernated, and waking resumes it instead of opening a bare shell. Needs preserved sessions."
        ))

        sidebarHibernatingSwitch.target = self
        sidebarHibernatingSwitch.action = #selector(sidebarHibernatingToggled(_:))
        addFullWidth(switchRow("Show Hibernating in the sidebar", control: sidebarHibernatingSwitch), to: stack)
        stack.addArrangedSubview(caption(
            "Lists hibernated projects at the bottom of the sidebar. Hidden, the filter skips them too; "
            + "Wake Project in the command palette (⌘K) and zetty wake still reach them."
        ))

        // Not a config key: login-item state is owned by the system, so a
        // key here would be a second source of truth with a precedence rule.
        stack.addArrangedSubview(spacer())
        stack.addArrangedSubview(sectionHeader("Startup"))
        loginItemSwitch.target = self
        loginItemSwitch.action = #selector(loginItemToggled(_:))
        addFullWidth(switchRow("Launch at login", control: loginItemSwitch), to: stack)
        loginItemNote.font = ZTheme.chromeFont(size: 11)
        loginItemNote.textColor = ZTheme.current.fg3Color
        stack.addArrangedSubview(loginItemNote)
        return stack
    }

    /// Files: the per-pane file tree and the read-only file viewer.
    private func buildFilesTab() -> NSView {
        let stack = sectionStack()

        stack.addArrangedSubview(sectionHeader("File Tree"))
        stack.addArrangedSubview(caption(
            "Toggle it from the pane gutter or Ctrl+B e. By default it shows the raw filesystem."
        ))
        showHiddenSwitch.target = self
        showHiddenSwitch.action = #selector(showHiddenToggled(_:))
        addFullWidth(switchRow("Show hidden files", control: showHiddenSwitch), to: stack)
        respectGitignoreSwitch.target = self
        respectGitignoreSwitch.action = #selector(respectGitignoreToggled(_:))
        addFullWidth(switchRow("Hide files ignored by Git", control: respectGitignoreSwitch), to: stack)
        configureField(treeIgnoreField, placeholder: "node_modules, .build")
        addFullWidth(controlRow("Also hide", control: treeIgnoreField, width: 240), to: stack)
        configureField(treeWidthField, placeholder: "\(Int(FileTreeSettings.defaultWidth))", alignment: .right)
        addFullWidth(controlRow("Width (points)", control: treeWidthField, width: 64), to: stack)
        stack.addArrangedSubview(caption("Also hide takes comma-separated names. Width applies to trees opened from now on."))

        stack.addArrangedSubview(spacer())
        stack.addArrangedSubview(sectionHeader("File Viewer"))
        configureField(highlightField, placeholder: "off")
        addFullWidth(controlRow("Highlight command", control: highlightField, width: 300), to: stack)
        stack.addArrangedSubview(caption(
            "The file is piped through this command and its ANSI colors are shown. Leave it "
            + "blank for plain text. Default: \(AppConfig.defaultViewerHighlightCommand)"
        ))
        configureField(viewerMaxField, placeholder: "2", alignment: .right)
        addFullWidth(controlRow("Largest file shown (MB)", control: viewerMaxField, width: 64), to: stack)
        return stack
    }

    /// Keys: the tmux-style prefix layer.
    private func buildKeysTab() -> NSView {
        let stack = sectionStack()
        stack.addArrangedSubview(caption(
            "Press the prefix, then a key: % \" split · h j k l focus · x close · z zoom · "
            + "c new tab · [ copy mode. ⌘ shortcuts are separate and always work."
        ))
        configureField(prefixField, placeholder: "ctrl+b")
        addFullWidth(controlRow("Prefix key", control: prefixField, width: 140), to: stack)
        tmuxPassthroughSwitch.target = self
        tmuxPassthroughSwitch.action = #selector(tmuxPassthroughToggled(_:))
        addFullWidth(switchRow("Send the prefix to tmux or screen", control: tmuxPassthroughSwitch), to: stack)
        stack.addArrangedSubview(caption(
            "While tmux or screen runs in a pane, its prefix goes to it (Ctrl+B d detaches) "
            + "instead of arming Zetty's prefix layer."
        ))

        stack.addArrangedSubview(spacer())
        stack.addArrangedSubview(sectionHeader("Bindings"))
        stack.addArrangedSubview(caption(
            "One per line, added on top of the defaults: bind = <key> <command> for the prefix "
            + "layer, copy-bind = <key> <command> for copy mode. For example: bind = s split-vertical"
        ))
        addFullWidth(textEditor(bindingsTextView, height: 130), to: stack)
        addFullWidth(applyRow(status: bindingsStatus, action: #selector(applyBindings(_:))), to: stack)
        return stack
    }

    /// Terminal: ghostty directives forwarded verbatim to every pane.
    private func buildTerminalTab() -> NSView {
        let stack = sectionStack()
        stack.addArrangedSubview(sectionHeader("Ghostty Settings"))
        stack.addArrangedSubview(caption(
            "One key = value per line, passed to the terminal as-is: cursor-style = bar, "
            + "window-padding-x = 8, keybind = …. Font and font size from Appearance show "
            + "up here too.",
            link: "key = value", url: "https://ghostty.org/docs/config/reference"
        ))
        addFullWidth(textEditor(ghosttyTextView, height: 220), to: stack)
        addFullWidth(applyRow(status: ghosttyStatus, action: #selector(applyGhostty(_:))), to: stack)
        stack.addArrangedSubview(caption(
            "If the terminal rejects a line it ignores all of them, and Zetty tells you once."
        ))
        return stack
    }

    /// A single-line config field: commits on Enter and on focus loss.
    private func configureField(_ field: NSTextField, placeholder: String,
                                alignment: NSTextAlignment = .natural) {
        field.placeholderString = placeholder
        field.alignment = alignment
        field.font = ZTheme.chromeFont(size: 12)
        field.delegate = self
        field.target = self
        field.action = #selector(fieldCommitted(_:))
    }

    /// A plain multi-line editor in a bordered scroll view, set up like
    /// `ProjectSettingsSheet.envTextView` — `autoresizingMask = [.width]` is
    /// what gives the text view a width on macOS 15 (see file-viewer rule).
    private func textEditor(_ textView: NSTextView, height: CGFloat) -> NSScrollView {
        textView.font = ZTheme.chromeFont(size: 12)
        textView.textColor = ZTheme.current.fgColor
        textView.backgroundColor = ZTheme.current.bg2Color
        textView.insertionPointColor = ZTheme.current.fgColor
        textView.isRichText = false
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.isAutomaticSpellingCorrectionEnabled = false
        textView.autoresizingMask = [.width]
        textView.minSize = NSSize(width: 0, height: height)
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude,
                                  height: CGFloat.greatestFiniteMagnitude)
        textView.isVerticallyResizable = true
        textView.textContainerInset = NSSize(width: 4, height: 6)

        let scroll = NSScrollView()
        scroll.documentView = textView
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = true
        scroll.backgroundColor = ZTheme.current.bg2Color
        scroll.borderType = .noBorder
        scroll.wantsLayer = true
        scroll.layer?.cornerRadius = 6
        scroll.layer?.borderWidth = 1
        scroll.layer?.borderColor = ZTheme.current.borderColor.cgColor
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.heightAnchor.constraint(equalToConstant: height).isActive = true
        return scroll
    }

    /// A status line beside an Apply button, for the text editors.
    private func applyRow(status: NSTextField, action: Selector) -> NSView {
        status.font = ZTheme.chromeFont(size: 11)
        status.textColor = ZTheme.current.fg3Color
        status.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let apply = NSButton(title: "Apply", target: self, action: action)
        apply.bezelStyle = .rounded
        apply.setContentHuggingPriority(.required, for: .horizontal)
        let row = NSStackView(views: [status, apply])
        row.orientation = .horizontal
        row.alignment = .top
        row.spacing = 8
        return row
    }

    /// Agents: attention notifications + per-harness status hooks.
    private func buildAgentsTab() -> NSView {
        let stack = sectionStack()

        stack.addArrangedSubview(sectionHeader("Notifications"))
        stack.addArrangedSubview(caption(
            "When an agent needs a decision. The badge shows the unread attention-pane "
            + "count; macOS notifications fire whenever you can't see the pane."
        ))
        notifySoundSwitch.target = self
        notifySoundSwitch.action = #selector(notifySoundToggled(_:))
        addFullWidth(switchRow("Attention sound", control: notifySoundSwitch), to: stack)
        notifyBadgeSwitch.target = self
        notifyBadgeSwitch.action = #selector(notifyBadgeToggled(_:))
        addFullWidth(switchRow("Dock badge", control: notifyBadgeSwitch), to: stack)
        notifySystemSwitch.target = self
        notifySystemSwitch.action = #selector(notifySystemToggled(_:))
        addFullWidth(switchRow("macOS notifications", control: notifySystemSwitch), to: stack)

        stack.addArrangedSubview(spacer())
        stack.addArrangedSubview(sectionHeader("Claude Code Integration"))
        stack.addArrangedSubview(caption(
            "Loads Zetty's mod into Claude Code, which reports each pane's usage and "
            + "rate limits to Zetty. Applies to agents started from now on; a "
            + "running one keeps what it started with."
        ))
        claudeModSwitch.target = self
        claudeModSwitch.action = #selector(claudeModToggled(_:))
        addFullWidth(switchRow("Load Zetty's mod", control: claudeModSwitch), to: stack)
        claudeToolsSwitch.target = self
        claudeToolsSwitch.action = #selector(claudeToolsToggled(_:))
        addFullWidth(switchRow("Let Claude open and read panes", control: claudeToolsSwitch), to: stack)

        stack.addArrangedSubview(spacer())
        stack.addArrangedSubview(sectionHeader("Status Hooks"))
        stack.addArrangedSubview(caption(
            "Install a hook so the harness reports agent status to Zetty. "
            + "Status shows as sidebar dots — green running, yellow needs-attention, dim idle."
        ))
        for harness in Harness.allCases {
            let (row, control) = harnessRow(harness)
            switches.append((harness, control))
            addFullWidth(row, to: stack)
        }
        stack.addArrangedSubview(caption("Restart the agent after enabling for the hook to take effect."))
        return stack
    }

    // MARK: Accounts tab

    private func buildAccountsTab() -> NSView {
        let stack = sectionStack()
        stack.addArrangedSubview(sectionHeader("Agent Accounts"))
        stack.addArrangedSubview(caption(
            "Run more than one login side by side — a work account in one tab, a "
            + "personal one in the next. Each account keeps its own credentials, "
            + "settings and history in its own directory; your existing login is "
            + "the Default account and is never touched."
        ))

        accountsTable.headerView = nil
        accountsTable.rowHeight = 34
        accountsTable.backgroundColor = ZTheme.current.bg2Color
        accountsTable.gridStyleMask = []
        accountsTable.selectionHighlightStyle = .regular
        accountsTable.dataSource = self
        accountsTable.delegate = self
        accountsTable.target = self
        if accountsTable.tableColumns.isEmpty {
            let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("account"))
            column.resizingMask = .autoresizingMask
            accountsTable.addTableColumn(column)
        }

        let scroll = NSScrollView()
        scroll.documentView = accountsTable
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = true
        scroll.backgroundColor = ZTheme.current.bg2Color
        scroll.borderType = .noBorder
        scroll.wantsLayer = true
        scroll.layer?.cornerRadius = 6
        scroll.layer?.borderWidth = 1
        scroll.layer?.borderColor = ZTheme.current.borderColor.cgColor
        scroll.translatesAutoresizingMaskIntoConstraints = false
        scroll.heightAnchor.constraint(equalToConstant: 150).isActive = true
        addFullWidth(scroll, to: stack)

        for (button, action) in [
            (addAccountButton, #selector(addAccountClicked)),
            (signInAccountButton, #selector(signInAccountClicked)),
            (checkAccountsButton, #selector(checkAccountsClicked)),
            (removeAccountButton, #selector(removeAccountClicked)),
        ] {
            button.target = self
            button.action = action
            button.font = ZTheme.chromeFont(size: 12)
        }
        checkAccountsButton.toolTip =
            "Ask each account who it is signed in as. Run on demand only — it starts one process per account."

        let buttons = NSStackView(views: [
            addAccountButton, signInAccountButton, checkAccountsButton, NSView(), removeAccountButton,
        ])
        buttons.orientation = .horizontal
        buttons.spacing = 8
        addFullWidth(buttons, to: stack)

        accountsStatusLabel.font = ZTheme.chromeFont(size: 11)
        accountsStatusLabel.textColor = ZTheme.current.fg3Color
        stack.addArrangedSubview(accountsStatusLabel)

        stack.addArrangedSubview(caption(
            "Set a project's account in Project Settings, or pick one per pane when "
            + "you open a tab. An account applies to NEW panes — an open pane keeps "
            + "the one it started with."
        ))
        return stack
    }

    /// Jumps to a pane — used by the status-bar account chip (the discoverable
    /// route into account management) and by the command palette's per-pane
    /// Settings entries.
    func selectTab(_ tab: Tab) {
        showPage(tab)
    }

    // MARK: Staying in front

    private var sheetObservers: [NSObjectProtocol] = []

    /// At floating level Settings would cover the sheets of Zetty's other
    /// windows (Project Settings, the clone sheet, alerts), so it drops to
    /// the normal level while any of them shows one and floats again after.
    private func observeOtherWindowsSheets() {
        let center = NotificationCenter.default
        for name in [NSWindow.willBeginSheetNotification, NSWindow.didEndSheetNotification] {
            sheetObservers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] note in
                guard let self, (note.object as? NSWindow) !== self.window else { return }
                // didEndSheet arrives while the sheet is still attached.
                DispatchQueue.main.async { self.updateLevelForOtherSheets() }
            })
        }
    }

    private func updateLevelForOtherSheets() {
        guard let window else { return }
        let otherSheet = NSApp.windows.contains { $0 !== window && $0.isVisible && $0.attachedSheet != nil }
        window.level = otherSheet ? .normal : .floating
    }

    deinit {
        sheetObservers.forEach(NotificationCenter.default.removeObserver)
    }

    private func refreshAccounts() {
        accountRows = accountsProvider?() ?? []
        accountsTable.reloadData()
        updateAccountButtons()
        guard !accountRows.isEmpty else {
            accountsStatusLabel.stringValue =
                "No accounts yet — the Default login is in use everywhere."
            return
        }
        // The shim command is the only way to know `claude-<name>` exists at all.
        var status = "\(accountRows.count) account\(accountRows.count == 1 ? "" : "s"), "
            + "plus the Default login.  Run one from any terminal with "
            + accountRows.map(AccountShim.name(for:)).joined(separator: ", ") + "."
        // A shim we could not write because something else owns that name.
        let conflicts = AccountShimInstaller.conflicts(accounts: accountRows)
        if !conflicts.isEmpty {
            status += "  ⚠ " + conflicts.joined(separator: ", ")
                + " already exist in ~/.local/bin and were left untouched."
        }
        accountsStatusLabel.stringValue = status
    }

    private func updateAccountButtons() {
        let selected = accountsTable.selectedRow
        let hasSelection = accountRows.indices.contains(selected)
        signInAccountButton.isEnabled = hasSelection
        removeAccountButton.isEnabled = hasSelection
        checkAccountsButton.isEnabled = !accountRows.isEmpty
    }

    private var selectedAccount: AgentAccount? {
        accountRows.indices.contains(accountsTable.selectedRow)
            ? accountRows[accountsTable.selectedRow] : nil
    }

    @objc private func addAccountClicked() {
        guard let window else { return }
        AddAccountSheet.present(
            existing: accountRows,
            agentID: AgentAccountSupport.defaultAgentID,
            on: window
        ) { [weak self] account, selections, signIn in
            self?.onAddAccount?(account, selections, signIn)
            self?.refreshAccounts()
        }
    }

    @objc private func signInAccountClicked() {
        guard let account = selectedAccount else { return }
        onSignInAccount?(account)
    }

    @objc private func checkAccountsClicked() {
        checkAccountsButton.isEnabled = false
        accountsStatusLabel.stringValue = "Checking…"
        onCheckAccounts? { [weak self] in
            self?.refreshAccounts()
        }
    }

    @objc private func removeAccountClicked() {
        guard let account = selectedAccount else { return }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Remove the account \u{201C}\(account.name)\u{201D}?"
        // Never offer to delete the directory: it holds a live login. Say so, or
        // people will believe removing the account signed them out.
        alert.informativeText =
            "Zetty forgets the account. Its directory — \(account.directory) — is left on "
            + "disk, so you stay signed in there and can add it back.\n\nPanes and projects "
            + "using it fall back to the Default login."
        alert.addButton(withTitle: "Remove")
        alert.addButton(withTitle: "Cancel")
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        onRemoveAccount?(account)
        refreshAccounts()
    }

    /// A justified label + switch row (same anatomy as the harness rows).
    private func switchRow(_ title: String, control: NSSwitch) -> NSView {
        let label = NSTextField(labelWithString: title)
        label.font = ZTheme.chromeFont(size: 13, weight: .medium)
        label.textColor = ZTheme.current.fgColor
        label.translatesAutoresizingMaskIntoConstraints = false
        control.translatesAutoresizingMaskIntoConstraints = false

        let row = NSView()
        row.translatesAutoresizingMaskIntoConstraints = false
        row.addSubview(label)
        row.addSubview(control)
        NSLayoutConstraint.activate([
            row.heightAnchor.constraint(equalToConstant: 28),
            label.leadingAnchor.constraint(equalTo: row.leadingAnchor),
            label.centerYAnchor.constraint(equalTo: row.centerYAnchor),
            control.trailingAnchor.constraint(equalTo: row.trailingAnchor),
            control.centerYAnchor.constraint(equalTo: row.centerYAnchor),
        ])
        return row
    }

    /// A justified label + popup row (same anatomy as the switch rows).
    private func popupRow(_ title: String, popup: NSPopUpButton) -> NSView {
        let label = NSTextField(labelWithString: title)
        label.font = ZTheme.chromeFont(size: 13, weight: .medium)
        label.textColor = ZTheme.current.fgColor
        label.translatesAutoresizingMaskIntoConstraints = false
        popup.translatesAutoresizingMaskIntoConstraints = false

        let row = NSView()
        row.translatesAutoresizingMaskIntoConstraints = false
        row.addSubview(label)
        row.addSubview(popup)
        NSLayoutConstraint.activate([
            row.heightAnchor.constraint(equalToConstant: 28),
            label.leadingAnchor.constraint(equalTo: row.leadingAnchor),
            label.centerYAnchor.constraint(equalTo: row.centerYAnchor),
            popup.trailingAnchor.constraint(equalTo: row.trailingAnchor),
            popup.centerYAnchor.constraint(equalTo: row.centerYAnchor),
            popup.widthAnchor.constraint(greaterThanOrEqualToConstant: 140),
        ])
        return row
    }

    /// A justified label + arbitrary control row (same anatomy as the popup
    /// rows). `width` > 0 pins the control's width.
    private func controlRow(_ title: String, control: NSView, width: CGFloat) -> NSView {
        let label = NSTextField(labelWithString: title)
        label.font = ZTheme.chromeFont(size: 13, weight: .medium)
        label.textColor = ZTheme.current.fgColor
        label.translatesAutoresizingMaskIntoConstraints = false
        control.translatesAutoresizingMaskIntoConstraints = false

        let row = NSView()
        row.translatesAutoresizingMaskIntoConstraints = false
        row.addSubview(label)
        row.addSubview(control)
        var constraints = [
            row.heightAnchor.constraint(equalToConstant: 28),
            label.leadingAnchor.constraint(equalTo: row.leadingAnchor),
            label.centerYAnchor.constraint(equalTo: row.centerYAnchor),
            control.trailingAnchor.constraint(equalTo: row.trailingAnchor),
            control.centerYAnchor.constraint(equalTo: row.centerYAnchor),
        ]
        if width > 0 {
            constraints.append(control.widthAnchor.constraint(equalToConstant: width))
        }
        NSLayoutConstraint.activate(constraints)
        return row
    }

    // MARK: - Appearance

    /// Syncs the appearance + theme popups with the config on disk.
    private func refreshAppearance() {
        let config = currentConfig
        if let index = AppearanceMode.allCases.firstIndex(of: config.appearance) {
            appearancePopup.selectItem(at: index)
        }
        let dark = ZColorScheme.named(config.themeDark) ?? .midnight
        if let index = ZColorScheme.darkSchemes.firstIndex(of: dark) {
            darkThemePopup.selectItem(at: index)
        }
        let light = ZColorScheme.named(config.themeLight) ?? .paper
        if let index = ZColorScheme.lightSchemes.firstIndex(of: light) {
            lightThemePopup.selectItem(at: index)
        }
        if let index = SidebarPosition.allCases.firstIndex(of: config.sidebarPosition) {
            sidebarPositionPopup.selectItem(at: index)
        }
        if let family = config.ghosttyValue("font-family") {
            // A hand-edited family missing from the monospace scan still shows.
            if fontPopup.item(withTitle: family) == nil { fontPopup.addItem(withTitle: family) }
            fontPopup.selectItem(withTitle: family)
        } else {
            fontPopup.selectItem(at: 0)
        }
        let size = config.ghosttyValue("font-size").flatMap(Double.init)
        // Locale-independent (no grouping / "," decimals) so the value round-trips
        // through the config file and Double.init.
        fontSizeField.stringValue = size.map { $0 == $0.rounded() ? String(Int($0)) : String($0) } ?? ""
        fontSizeStepper.doubleValue = size ?? Double(ZTheme.defaultFontSize)
    }

    @objc private func appearancePicked(_ sender: NSPopUpButton) {
        let modes = AppearanceMode.allCases
        guard (0..<modes.count).contains(sender.indexOfSelectedItem) else { return }
        onSetAppearance?(modes[sender.indexOfSelectedItem])
        rebuildAfterThemeChange()
    }

    @objc private func darkThemePicked(_ sender: NSPopUpButton) {
        let schemes = ZColorScheme.darkSchemes
        guard (0..<schemes.count).contains(sender.indexOfSelectedItem) else { return }
        onSelectTheme?(schemes[sender.indexOfSelectedItem])
        rebuildAfterThemeChange()
    }

    @objc private func lightThemePicked(_ sender: NSPopUpButton) {
        let schemes = ZColorScheme.lightSchemes
        guard (0..<schemes.count).contains(sender.indexOfSelectedItem) else { return }
        onSelectTheme?(schemes[sender.indexOfSelectedItem])
        rebuildAfterThemeChange()
    }

    @objc private func fontPicked(_ sender: NSPopUpButton) {
        guard sender.indexOfSelectedItem >= 0 else { return }
        commitFontFamily(sender.indexOfSelectedItem == 0 ? "" : (sender.titleOfSelectedItem ?? ""))
    }

    @objc private func fontSizeTyped(_ sender: NSTextField) {
        commitFontSize(sender.stringValue)
    }

    @objc private func fontSizeStepped(_ sender: NSStepper) {
        let value = sender.doubleValue
        fontSizeField.stringValue = value == value.rounded() ? String(Int(value)) : String(value)
        commitFontSize(fontSizeField.stringValue)
    }

    /// Persists a font-family choice when it differs from the config (the
    /// commit can arrive via action, dropdown delegate, AND focus loss — the
    /// no-op guard keeps the overlap from re-applying). The window content is
    /// deliberately NOT rebuilt here: rebuilding mid-interaction flickers and
    /// drops focus; this window re-fonts on its next open instead.
    private func commitFontFamily(_ raw: String) {
        let value = raw.trimmingCharacters(in: .whitespaces)
        let family: String? = (value.isEmpty || value == Self.defaultFontItem) ? nil : value
        let current = currentConfig.ghosttyValue("font-family")
        guard family != current else { return }
        onSetFontFamily?(family)
    }

    /// Persists a font-size edit when it differs from the config; unparseable
    /// text reverts to the config's value, blank means default. No rebuild —
    /// see `commitFontFamily`.
    private func commitFontSize(_ raw: String) {
        let value = raw.trimmingCharacters(in: .whitespaces)
        let current = currentConfig.ghosttyValue("font-size").flatMap(Double.init)
        guard !value.isEmpty else {
            guard current != nil else { return }
            onSetFontSize?(nil)   // blank → default
            return
        }
        guard let size = Double(value) else {
            refreshAppearance()   // unparseable → revert to the config's value
            return
        }
        let clamped = min(max(size, Self.fontSizeRange.lowerBound), Self.fontSizeRange.upperBound)
        guard clamped != current else { return }
        fontSizeStepper.doubleValue = clamped
        onSetFontSize?(Float(clamped))
    }

    @objc private func sidebarPositionPicked(_ sender: NSPopUpButton) {
        let positions = SidebarPosition.allCases
        guard (0..<positions.count).contains(sender.indexOfSelectedItem) else { return }
        onSetSidebarPosition?(positions[sender.indexOfSelectedItem])
    }

    /// Re-themes this window after an appearance/scheme change made from it:
    /// token colors are baked into the labels at build time, so the content is
    /// rebuilt against the new palette (staying on the same page).
    private func rebuildAfterThemeChange() {
        switches.removeAll()
        window?.appearance = ZTheme.current.appearance
        window?.backgroundColor = ZTheme.current.bg1Color
        window?.contentView = buildContent()  // reopens `selectedTab`
    }

    private func harnessRow(_ harness: Harness) -> (NSView, NSSwitch) {
        let row = NSView()
        row.translatesAutoresizingMaskIntoConstraints = false

        let name = NSTextField(labelWithString: harness.displayName)
        name.font = ZTheme.chromeFont(size: 13, weight: .medium)
        name.textColor = ZTheme.current.fgColor
        name.translatesAutoresizingMaskIntoConstraints = false

        let toggle = NSSwitch()
        toggle.target = self
        toggle.action = #selector(switchToggled(_:))
        toggle.translatesAutoresizingMaskIntoConstraints = false

        row.addSubview(name)
        row.addSubview(toggle)
        NSLayoutConstraint.activate([
            row.heightAnchor.constraint(equalToConstant: 28),
            name.leadingAnchor.constraint(equalTo: row.leadingAnchor),
            name.centerYAnchor.constraint(equalTo: row.centerYAnchor),
            toggle.trailingAnchor.constraint(equalTo: row.trailingAnchor),
            toggle.centerYAnchor.constraint(equalTo: row.centerYAnchor),
        ])
        return (row, toggle)
    }

    private func sectionHeader(_ text: String) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.font = .systemFont(ofSize: 15, weight: .semibold)
        label.textColor = ZTheme.current.fgColor
        return label
    }

    /// A caption label; when `link`/`url` are given, that substring becomes a
    /// clickable hyperlink (accent-colored, per the design rules).
    private func caption(_ text: String, link: String? = nil, url: String? = nil) -> NSTextField {
        let label = NSTextField(wrappingLabelWithString: text)
        label.font = .systemFont(ofSize: 11)
        label.textColor = ZTheme.current.fg3Color
        label.translatesAutoresizingMaskIntoConstraints = false
        label.widthAnchor.constraint(lessThanOrEqualToConstant: 420).isActive = true

        if let link, let url = url.flatMap(URL.init(string:)),
           let range = text.range(of: link) {
            let attributed = NSMutableAttributedString(string: text, attributes: [
                .font: NSFont.systemFont(ofSize: 11),
                .foregroundColor: ZTheme.current.fg3Color,
            ])
            attributed.addAttributes([
                .link: url,
                .foregroundColor: ZTheme.current.accentColor,
                .underlineStyle: NSUnderlineStyle.single.rawValue,
            ], range: NSRange(range, in: text))
            label.attributedStringValue = attributed
            // Selectable is what makes the .link attribute clickable in a label.
            label.isSelectable = true
            label.allowsEditingTextAttributes = true
        }
        return label
    }

    private func spacer() -> NSView {
        let v = NSView()
        v.translatesAutoresizingMaskIntoConstraints = false
        v.heightAnchor.constraint(equalToConstant: 8).isActive = true
        return v
    }

    private func abbreviatedConfigPath() -> String {
        let home = NSHomeDirectory()
        let path = configURL.path
        return path.hasPrefix(home) ? "~" + path.dropFirst(home.count) : path
    }

    // MARK: - Sessions

    /// Syncs the preserve toggle + status line with the config and zmx state,
    /// and refreshes the orphaned-session count off-main.
    private func refreshSessions() {
        let config = currentConfig
        preserveSwitch.state = config.preserveSessions ? .on : .off
        handoffsSwitch.state = config.hibernateHandoffs ? .on : .off
        notifySoundSwitch.state = config.notifySound ? .on : .off
        notifyBadgeSwitch.state = config.notifyBadge ? .on : .off
        notifySystemSwitch.state = config.notifySystem ? .on : .off
        claudeModSwitch.state = config.claudeMod ? .on : .off
        claudeToolsSwitch.state = config.claudeTools ? .on : .off
        loginItemSwitch.state = SMAppService.mainApp.status == .enabled ? .on : .off

        // zmx ships inside Zetty, so the status line only appears when that
        // copy is missing or broken (a damaged bundle), to explain the toggle.
        let zmxPath = ZmxRunner.locate()
        sessionStatusLabel.isHidden = zmxPath != nil
        if zmxPath == nil {
            sessionStatusLabel.stringValue = "Zetty's zmx is missing. Reinstall Zetty to turn this on."
        }

        orphanButton.isHidden = true
        guard let zmx = zmxPath else { return }
        let liveIDs = liveSurfaceIDs()
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let existing = ZmxRunner.listZettySessions(zmxPath: zmx)
            let orphans = SessionPersistence.orphans(existing: existing, liveSurfaceIDs: liveIDs)
            DispatchQueue.main.async {
                guard let self else { return }
                self.orphanSessions = orphans
                self.orphanButton.title = "Kill \(orphans.count) Orphaned Session\(orphans.count == 1 ? "" : "s")"
                self.orphanButton.isHidden = orphans.isEmpty
            }
        }
    }

    @objc private func loginItemToggled(_ sender: NSSwitch) {
        let service = SMAppService.mainApp
        do {
            if sender.state == .on {
                try service.register()
                // The system may hold a new item for user approval; send them there.
                if service.status == .requiresApproval { SMAppService.openSystemSettingsLoginItems() }
            } else {
                try service.unregister()
            }
            ZettyLog.lifecycle.log(
                "login item: \(sender.state == .on ? "registered" : "unregistered") "
                + "(status \(service.status.rawValue))")
        } catch {
            // Ad-hoc-signed builds outside /Applications are the usual cause.
            sessionStatusLabel.isHidden = false
            sessionStatusLabel.stringValue = "Launch at login failed: \(error.localizedDescription)"
            ZettyLog.lifecycle.error("login item: \(error.localizedDescription)")
        }
        loginItemSwitch.state = service.status == .enabled ? .on : .off
    }

    @objc private func preserveToggled(_ sender: NSSwitch) {
        let enabling = sender.state == .on
        if !enabling {
            savePreserveSessions(false)
            refreshSessions()
            return
        }

        if ZmxRunner.locate() != nil {
            savePreserveSessions(true)
            refreshSessions()
            return
        }

        // The zmx inside the app is missing or broken: only a reinstall helps.
        sender.state = .off
        presentAlert(
            title: "Zetty's zmx is missing",
            message: "Session preservation uses the zmx that ships inside Zetty, and this copy of Zetty doesn't have a working one. Reinstall Zetty, then turn this on.",
            warning: true
        )
        refreshSessions()
    }

    /// Persists the toggle to the config file; the app's config watcher picks
    /// up the change and re-threads preservation (new panes only).
    private func savePreserveSessions(_ enabled: Bool) {
        set("preserve-sessions", enabled)
    }

    // MARK: - Config-backed controls

    /// The config as the core last read it (the app's snapshot), or the
    /// defaults while the core is not open (nothing can be saved then).
    private var currentConfig: AppConfig { configSnapshotProvider?()?.config ?? AppConfig() }

    /// What the core derived from that config: the editors' text, the
    /// Home folder. Nil while the core is not open.
    private var derived: Derived? { configSnapshotProvider?()?.derived }

    /// Saves one setting through the core, which writes nothing when the
    /// value is unchanged (a field commits on Enter AND on focus loss). The
    /// app applies the reply and refreshes this window from it.
    private func set(_ key: String, _ raw: String) {
        precondition(SettingsControlKeys.shown.contains(key), "\(key) has no control in Settings")
        guard let onSetValues else { return settingRefused(AppDelegate.noCore) }
        onSetValues([(key, raw)]) { [weak self] in self?.settingRefused($0) }
    }

    private func set(_ key: String, _ on: Bool) { set(key, on ? "true" : "false") }

    /// A save the core refused (nil: saved): logged, and the controls go
    /// back to the file's values.
    private func settingRefused(_ refusal: String?) {
        guard let refusal else { return }
        ZettyLog.lifecycle.error("settings: not saved: \(refusal)")
        refreshSessions()
        refreshConfigControls()
    }

    /// Syncs every control added for the General, Files, Keys and Terminal
    /// tabs (and the Sessions ones beside preservation) with the file.
    private func refreshConfigControls() {
        let config = currentConfig

        let home = derived?.homePathResolved ?? NSHomeDirectory()
        homePathLabel.stringValue = Self.abbreviated(home)
        homePathLabel.toolTip = home
        homeDefaultButton.isHidden = config.homePath == nil
        checkUpdatesSwitch.state = config.checkUpdates ? .on : .off
        serveRemoteSwitch.state = config.serveRemote ? .on : .off
        showRemoteSwitch.state = config.showRemoteMachines ? .on : .off
        sidebarHibernatingSwitch.state = config.showHibernatingInSidebar ? .on : .off
        if let state = tailnetStateProvider?() { showTailnetState(state) }
        showDeviceName()

        if let index = SessionsViewMode.allCases.firstIndex(of: config.sessionsView) {
            sessionsViewPopup.selectItem(at: index)
        }
        if let index = SessionsViewMode.allCases.firstIndex(of: config.tileManagerView) {
            tileManagerViewPopup.selectItem(at: index)
        }

        restoreScrollbackSwitch.state = config.restoreScrollback ? .on : .off
        restartRecoverySwitch.state = config.restartRecovery ? .on : .off
        zmxAutoMigrateSwitch.state = config.zmxAutoMigrate ? .on : .off
        serverSwitch.state = config.serverEnabled ? .on : .off
        showServerStatus(serverStatusProvider?() ?? "")
        holderGrants.isHidden = !config.serverEnabled
        holderGrants.refresh()
        serverTailnet.isHidden = !config.serverEnabled
        serverTailnet.refresh()
        sshHostsRow?.isHidden = !config.serverEnabled
        sshHostsCaption?.isHidden = !config.serverEnabled
        if sshHostsField.currentEditor() == nil {
            sshHostsField.stringValue = config.serverSSHHosts.joined(separator: ", ")
        }
        populateHibernatePopup(selecting: config.hibernateAfter)

        showHiddenSwitch.state = config.fileTree.showHidden ? .on : .off
        respectGitignoreSwitch.state = config.fileTree.respectGitignore ? .on : .off
        treeIgnoreField.stringValue = config.fileTree.extraIgnores.joined(separator: ", ")
        treeWidthField.stringValue = String(Int(config.fileTree.width))
        highlightField.stringValue = config.viewerHighlightCommand
        viewerMaxField.stringValue = Self.megabytes(config.viewerMaxBytes)

        let derived = self.derived
        prefixField.stringValue = derived?.prefix ?? ""
        tmuxPassthroughSwitch.state = config.keybindings.passPrefixToMultiplexer ? .on : .off
        if bindingsTextView.string == loadedBindingsText {
            bindingsTextView.string = derived?.bindingLinesText ?? ""
        }
        loadedBindingsText = derived?.bindingLinesText ?? ""
        if ghosttyTextView.string == loadedGhosttyText {
            ghosttyTextView.string = derived?.ghosttyText ?? ""
        }
        loadedGhosttyText = derived?.ghosttyText ?? ""
    }

    private static func abbreviated(_ path: String) -> String {
        let home = NSHomeDirectory()
        if path == home { return "~" }
        return path.hasPrefix(home + "/") ? "~" + path.dropFirst(home.count) : path
    }

    /// Bytes as megabytes for the viewer-size field: whole numbers plain, else
    /// one decimal. `String(format:)` is locale-independent, so the text
    /// round-trips through `Double.init`.
    private static func megabytes(_ bytes: Int) -> String {
        let value = Double(bytes) / 1_048_576
        return value == value.rounded() ? String(Int(value)) : String(format: "%.1f", value)
    }

    private static func viewModeTitle(_ mode: SessionsViewMode) -> String {
        switch mode {
        case .drawer: return "Docked"
        case .window: return "Window"
        }
    }

    private static func durationTitle(_ seconds: TimeInterval) -> String {
        if seconds == 0 { return "Never" }
        let whole = Int(seconds)
        if whole % 3600 == 0 { return "\(whole / 3600) hour" + (whole == 3600 ? "" : "s") }
        if whole % 60 == 0 { return "\(whole / 60) minutes" }
        return "\(whole) seconds"
    }

    /// The presets, plus the configured value when it's a hand-written one.
    private func populateHibernatePopup(selecting current: TimeInterval) {
        var values = Self.hibernatePresets
        if !values.contains(current) {
            values.append(current)
            values.sort()
        }
        hibernatePopup.removeAllItems()
        for value in values {
            hibernatePopup.addItem(withTitle: Self.durationTitle(value))
            hibernatePopup.lastItem?.representedObject = NSNumber(value: value)
        }
        if let index = values.firstIndex(of: current) { hibernatePopup.selectItem(at: index) }
    }

    @objc private func checkUpdatesToggled(_ sender: NSSwitch) {
        set("check-updates", sender.state == .on)
    }

    @objc private func serveRemoteToggled(_ sender: NSSwitch) {
        set("zetty-serve", sender.state == .on)
    }

    @objc private func showRemoteToggled(_ sender: NSSwitch) {
        set("zetty-remote-machines", sender.state == .on)
    }

    @objc private func sidebarHibernatingToggled(_ sender: NSSwitch) {
        set("zetty-sidebar-hibernating", sender.state == .on)
    }

    private func showDeviceName() {
        guard let name = deviceNameProvider?() else { return }
        deviceNameField.stringValue = ZettyDeviceName.suffix(of: name)
    }

    @objc private func deviceNameEntered(_ sender: NSTextField) {
        guard let renamed = onRename?(sender.stringValue) else { return }
        sender.stringValue = ZettyDeviceName.suffix(of: renamed)
    }

    /// Asks Tailscale for a page and opens the one it sends back, never the
    /// last one shown, which may have expired.
    @objc private func signInToTailscale(_ sender: Any?) {
        onSignIn?()
    }

    @objc private func signOutOfTailscale(_ sender: Any?) {
        onSignOut?()
    }

    @objc private func retryTailscale(_ sender: Any?) {
        onTryAgain?()
    }

    @objc private func showSignInCode(_ sender: Any?) {
        onShowSignInCode?()
    }

    /// The sign-in page Tailscale just sent, as a QR code over Settings.
    func presentSignInCode(url: URL, modules: [[Bool]]) {
        guard let window else { return }
        TailnetSignInSheet.present(over: window, url: url, modules: modules)
    }

    /// Why the old sign-in didn't move this launch, or nil to hide it.
    func showAdoptionNote(_ note: String?) {
        adoptionNoteLabel.stringValue = note ?? ""
        adoptionNoteLabel.isHidden = note == nil
    }

    /// The status line under the Other Macs switches, and which of Sign In…
    /// and Sign Out applies.
    func showTailnetState(_ state: TailnetState) {
        tailscaleStatusLabel.stringValue = Self.tailnetStatusText(state)
        if case .needsLogin = state {
            signInCodeButton.isEnabled = true
        } else {
            signInCodeButton.isEnabled = false
            TailnetSignInSheet.dismiss()
        }
        tryAgainButton.isHidden = { if case .failed = state { return false } else { return true } }()
        switch state {
        case .needsLogin:
            signInButton.isEnabled = true
            signOutButton.isEnabled = false
        case .running, .needsApproval:
            signInButton.isEnabled = false
            signOutButton.isEnabled = true
        case .failed:
            // Sign Out is the way out of a saved sign-in that can't be read:
            // it forgets it and starts over.
            signInButton.isEnabled = false
            signOutButton.isEnabled = true
        case .off, .starting:
            signInButton.isEnabled = false
            signOutButton.isEnabled = false
        }
        if case .running(let status) = state, let name = status.me?.hostName, !name.isEmpty,
           deviceNameField.currentEditor() == nil {
            deviceNameField.stringValue = ZettyDeviceName.suffix(of: name)
        }
    }

    static func tailnetStatusText(_ state: TailnetState) -> String {
        switch state {
        case .off: return "Off. Turn on either switch above, or Zetty's session server, to put this Mac on Tailscale."
        case .starting: return "Connecting to Tailscale…"
        case .needsLogin: return "Sign in to Tailscale to connect to your other Macs."
        case .needsApproval: return "Signed in. Waiting for your tailnet's admin to approve this Mac in Tailscale."
        case .failed(let message): return message
        case .running(let status):
            let name = status.me?.hostName ?? "this Mac"
            var text = status.loginName.map { "Connected as \($0) · \(name)." } ?? "Connected · \(name)."
            let others = PeerAdmission.otherUsersMacs(in: status)
            if others == 1 {
                text += " 1 Mac on your tailnet is signed in as someone else, so it won't show."
            } else if others > 1 {
                text += " \(others) Macs on your tailnet are signed in as someone else, so they won't show."
            }
            return text
        }
    }

    @objc private func restoreScrollbackToggled(_ sender: NSSwitch) {
        set("restore-scrollback", sender.state == .on)
    }

    @objc private func restartRecoveryToggled(_ sender: NSSwitch) {
        set("zetty-restart-recovery", sender.state == .on)
    }

    @objc private func zmxAutoMigrateToggled(_ sender: NSSwitch) {
        set("zetty-zmx-auto-migrate", sender.state == .on)
    }

    @objc private func serverToggled(_ sender: NSSwitch) {
        set("zetty-server", sender.state == .on)
        // Offered at the switch: the rows appear now, and fill in as the
        // server starts.
        holderGrants.isHidden = sender.state != .on
        holderGrants.refresh(pollFor: 15)
        serverTailnet.isHidden = sender.state != .on
        serverTailnet.refresh(pollFor: 15)
        sshHostsRow?.isHidden = sender.state != .on
        sshHostsCaption?.isHidden = sender.state != .on
    }

    /// Keeps the usable names, each once, and shows what was kept.
    @objc private func sshHostsEntered(_ sender: NSTextField) {
        let hosts = SSHServerHost.usable(sender.stringValue.split(separator: ",").map(String.init))
        sender.stringValue = hosts.joined(separator: ", ")
        set("zetty-server-ssh-hosts", hosts.joined(separator: ", "))
    }

    /// The server's service line (`zettyd service status`, or an error).
    func showServerStatus(_ line: String) {
        serverStatusCaption.stringValue = line.isEmpty ? "" : "Server: \(line)"
        serverStatusCaption.isHidden = line.isEmpty
    }

    @objc private func hibernateAfterPicked(_ sender: NSPopUpButton) {
        guard let value = (sender.selectedItem?.representedObject as? NSNumber)?.doubleValue else { return }
        set("hibernate-after", String(Int(value)))
    }

    @objc private func showHiddenToggled(_ sender: NSSwitch) {
        set("zetty-file-tree-show-hidden", sender.state == .on)
    }

    @objc private func respectGitignoreToggled(_ sender: NSSwitch) {
        set("zetty-file-tree-respect-gitignore", sender.state == .on)
    }

    @objc private func tmuxPassthroughToggled(_ sender: NSSwitch) {
        set("zetty-tmux-passthrough", sender.state == .on)
    }

    @objc private func sessionsViewPicked(_ sender: NSPopUpButton) {
        let modes = SessionsViewMode.allCases
        guard (0..<modes.count).contains(sender.indexOfSelectedItem) else { return }
        onSetSessionsView?(modes[sender.indexOfSelectedItem])
    }

    @objc private func tileManagerViewPicked(_ sender: NSPopUpButton) {
        let modes = SessionsViewMode.allCases
        guard (0..<modes.count).contains(sender.indexOfSelectedItem) else { return }
        onSetTileManagerView?(modes[sender.indexOfSelectedItem])
    }

    @objc private func chooseHomeDirectory(_ sender: Any?) {
        guard let window else { return }
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        panel.prompt = "Choose"
        panel.message = "Choose the directory new Home tabs and panes open in"
        panel.directoryURL = URL(fileURLWithPath: derived?.homePathResolved ?? NSHomeDirectory())
        panel.beginSheetModal(for: window) { [weak self] response in
            guard response == .OK, let path = panel.url?.path else { return }
            self?.onSetHomeDirectory?(path)
            self?.refreshConfigControls()
        }
    }

    @objc private func resetHomeDirectory(_ sender: Any?) {
        onSetHomeDirectory?(NSHomeDirectory())
        refreshConfigControls()
    }

    /// Enter in any single-line config field.
    @objc private func fieldCommitted(_ sender: NSTextField) {
        commitField(sender)
    }

    /// Writes one single-line field. Unparseable input reverts to the file's
    /// value rather than saving something the parser would drop.
    private func commitField(_ field: NSTextField) {
        let value = field.stringValue.trimmingCharacters(in: .whitespaces)
        switch field {
        case treeIgnoreField:
            set("zetty-file-tree-ignore", value)   // the core splits at commas
        case treeWidthField:
            if value.isEmpty {
                set("zetty-file-tree-width", String(Int(FileTreeSettings.defaultWidth)))
            } else if let width = Double(value), width > 0, width < 100_000 {
                set("zetty-file-tree-width", String(Int(width.rounded())))
            }
        case highlightField:
            // Blank is "off", the word the file writes for it.
            set("viewer-highlight-command", value.isEmpty ? "off" : value)
        case viewerMaxField:
            if value.isEmpty {
                set("viewer-max-bytes", String(AppConfig.defaultViewerMaxBytes))
            } else if let megabytes = Double(value), megabytes > 0, megabytes < 1_000_000 {
                set("viewer-max-bytes", String(max(1, Int(megabytes * 1_048_576))))
            }
        case prefixField:
            let result = KeyBindingConfiguration.editing(prefix: value, lines: derived?.bindingLinesText ?? "")
            guard result.issues.isEmpty else {
                showStatus(bindingsStatus, issues: result.issues)
                break
            }
            replaceKeyLines(result.lines, issues: [])
        default:
            return
        }
        refreshConfigControls()
    }

    @objc private func applyBindings(_ sender: Any?) {
        let result = KeyBindingConfiguration.editing(prefix: derived?.prefix ?? "",
                                                     lines: bindingsTextView.string)
        // Applied even with issues: the good lines land, the bad ones are named.
        loadedBindingsText = bindingsTextView.string   // keep the typed text on refresh
        replaceKeyLines(result.lines, issues: result.issues)
    }

    /// The file's key lines replaced by `lines` (checked by the key layer,
    /// then committed); the status names `issues` and any refusal.
    private func replaceKeyLines(_ lines: [KeyLine], issues: [String]) {
        guard let onChangeConfig else { return showStatus(bindingsStatus, issues: issues + [AppDelegate.noCore]) }
        onChangeConfig("bind", { $0.keyLines = lines }) { [weak self] refusal in
            guard let self else { return }
            self.showStatus(self.bindingsStatus, issues: issues + (refusal.map { [$0] } ?? []))
            self.refreshConfigControls()
        }
    }

    /// The editor's lines as the core reads them (terminal lines kept, the
    /// rest named), checked by libghostty, then committed.
    @objc private func applyGhostty(_ sender: Any?) {
        let text = ghosttyTextView.string
        guard let onChangeConfig, case .ghosttyLines(let directives, let issues)? = pureConfig?(.ghosttyLines(text: text))
        else { return showStatus(ghosttyStatus, issues: [AppDelegate.noCore]) }
        loadedGhosttyText = text
        onChangeConfig("ghostty", { $0.ghostty = directives }) { [weak self] refusal in
            guard let self else { return }
            self.showStatus(self.ghosttyStatus, issues: issues + (refusal.map { [$0] } ?? []))
            self.refreshConfigControls()
        }
    }

    /// "Applied." or the lines that were skipped, in the error color. A
    /// rejected prefix skips everything; otherwise the good lines did land.
    private func showStatus(_ label: NSTextField, issues: [String]) {
        if issues.isEmpty {
            label.stringValue = "Applied."
            label.textColor = ZTheme.current.fg3Color
        } else {
            label.stringValue = "Skipped: " + issues.joined(separator: "; ")
            label.textColor = ZTheme.current.redColor
        }
    }

    // MARK: - Command Line

    /// Syncs the CLI install state (symlink at ~/.local/bin/zetty → this
    /// build's app binary, which runs in CLI mode when given a command, or
    /// its zetty-rs while zetty-server is on).
    private func refreshCLI() {
        switch CLILink.status() {
        case .current:
            cliStatusLabel.stringValue = "installed: ~/.local/bin/zetty"
            cliInstallButton.title = "Reinstall CLI"
        case .outdated:
            cliStatusLabel.stringValue = "outdated — points to another build; reinstall recommended"
            cliInstallButton.title = "Reinstall CLI"
        case .notInstalled:
            cliStatusLabel.stringValue = "not installed"
            cliInstallButton.title = "Install CLI"
        }
    }

    @objc private func installCLI(_ sender: Any?) {
        CLILink.install()
        refreshCLI()
    }

    @objc private func notifySoundToggled(_ sender: NSSwitch) {
        set("notify-sound", sender.state == .on)
    }

    @objc private func notifyBadgeToggled(_ sender: NSSwitch) {
        set("notify-badge", sender.state == .on)
    }

    @objc private func notifySystemToggled(_ sender: NSSwitch) {
        set("notify-system", sender.state == .on)
    }

    @objc private func claudeModToggled(_ sender: NSSwitch) {
        set("zetty-claude-mod", sender.state == .on)
    }

    @objc private func handoffsToggled(_ sender: NSSwitch) {
        set("zetty-hibernate-handoffs", sender.state == .on)
    }

    @objc private func claudeToolsToggled(_ sender: NSSwitch) {
        set("zetty-claude-tools", sender.state == .on)
    }

    @objc private func killOrphans(_ sender: Any?) {
        guard let zmx = ZmxRunner.locate(), !orphanSessions.isEmpty else { return }
        ZmxRunner.kill(sessions: orphanSessions, zmxPath: zmx)
        orphanButton.isHidden = true
        // Re-check shortly after the background kill has had a moment.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) { [weak self] in
            self?.refreshSessions()
        }
    }

    // MARK: - Editor picker

    /// Fills the dropdown with the installed editors (EditorCatalog roster)
    /// and selects the config's current `editor` (appending it if it's
    /// something off-roster, so a hand-set value still shows).
    private func populateEditorPopup() {
        editorApps = EditorCatalog.installed()

        let current = currentConfig.editor?
            .trimmingCharacters(in: .whitespaces) ?? ""

        // A hand-configured editor outside the roster still gets an entry.
        if !current.isEmpty,
           !editorApps.contains(where: { EditorCatalog.matches($0, editor: current) }),
           let url = EditorCatalog.resolve(current) {
            editorApps.append(url)
        }

        editorPopup.removeAllItems()
        editorPopup.addItem(withTitle: "System Default")
        for url in editorApps {
            editorPopup.addItem(withTitle: EditorCatalog.displayName(of: url))
            editorPopup.lastItem?.image = EditorCatalog.icon(for: url, size: 16)
        }

        if !current.isEmpty,
           let index = editorApps.firstIndex(where: { EditorCatalog.matches($0, editor: current) }) {
            editorPopup.selectItem(at: index + 1)
        } else {
            editorPopup.selectItem(at: 0)
        }
    }

    /// Persists the picked editor to the config (`nil` for System Default).
    @objc private func editorPicked(_ sender: NSPopUpButton) {
        let index = sender.indexOfSelectedItem
        let editor = index <= 0 || index > editorApps.count
            ? nil
            : EditorCatalog.displayName(of: editorApps[index - 1])
        if let editor {
            set("editor", editor)
        } else {
            onChangeConfig?("editor", { $0.editor = nil }) { [weak self] in self?.settingRefused($0) }
        }
    }

    // MARK: - Actions

    /// Opens the config in the app named by the config's `editor` key (app name
    /// or bundle id); when unset/unresolvable, the system default app for the
    /// file. Seeds the file first so there's something to open.
    @objc private func openConfig(_ sender: Any?) {
        if !FileManager.default.fileExists(atPath: configURL.path) { seedConfigFile?() }
        if let editor = currentConfig.editor, let appURL = EditorCatalog.resolve(editor) {
            NSWorkspace.shared.open([configURL], withApplicationAt: appURL,
                                    configuration: NSWorkspace.OpenConfiguration())
        } else {
            NSWorkspace.shared.open(configURL)
        }
    }

    @objc private func switchToggled(_ sender: NSSwitch) {
        guard let harness = switches.first(where: { $0.control === sender })?.harness else { return }
        let outcome = sender.state == .on ? installer.install(harness) : installer.uninstall(harness)
        switch outcome {
        case .installed, .uninstalled, .alreadyInstalled:
            // Claude reads settings.json from its config dir, so every account
            // needs the same change written into its own copy — otherwise this
            // toggle would only ever cover the Default login.
            // Each harness keeps hooks inside its config dir, so accounts need
            // the same change written into their own copies.
            if harness == .claude || harness == .codex { onHooksChanged?() }
            break   // the switch already reflects the new state
        case let .conflict(snippet):
            sender.state = .off
            presentAlert(title: "\(harness.displayName): manual step needed",
                         message: "A hooks: block already exists in your config, so add these entries yourself:\n\n\(snippet)")
        case let .failed(message):
            sender.state = (sender.state == .on) ? .off : .on   // revert
            presentAlert(title: "\(harness.displayName) hook change failed", message: message, warning: true)
        }
    }

    private func presentAlert(title: String, message: String, warning: Bool = false) {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = message
        if warning { alert.alertStyle = .warning }
        if let window { alert.beginSheetModal(for: window) }
        else { alert.runModal() }
    }
}

// MARK: - Font size field commits (NSTextFieldDelegate)

extension SettingsWindowController: NSTextFieldDelegate {

    /// Typed values commit on focus loss, not just Enter.
    func controlTextDidEndEditing(_ notification: Notification) {
        guard let field = notification.object as? NSTextField else { return }
        if field === fontSizeField {
            commitFontSize(fontSizeField.stringValue)
        } else {
            commitField(field)
        }
    }
}

/// Top-anchored document view for the scrolling Settings pages.
private final class FlippedView: NSView {
    override var isFlipped: Bool { true }
}

// MARK: - Sidebar row

/// One page in the Settings sidebar: a white SF Symbol on a rounded square
/// filled from the project palette, then the page name. Selected is a `bg3`
/// fill, hover `bg2`, never a saturated block.
private final class SettingsSidebarRow: NSView {

    private let onSelect: () -> Void
    private let label: NSTextField
    private var hovering = false { didSet { updateColors() } }
    var isSelected = false { didSet { updateColors() } }

    init(tab: SettingsWindowController.Tab, onSelect: @escaping () -> Void) {
        self.onSelect = onSelect
        label = NSTextField(labelWithString: tab.rawValue)
        super.init(frame: .zero)
        wantsLayer = true
        layer?.cornerRadius = 7
        translatesAutoresizingMaskIntoConstraints = false

        let square = NSView()
        square.wantsLayer = true
        square.layer?.cornerRadius = 6
        square.layer?.backgroundColor = ZTheme.projectDeepColor(id: tab.hue)?.cgColor
        square.translatesAutoresizingMaskIntoConstraints = false

        let symbol = tab.symbols.lazy
            .compactMap { NSImage(systemSymbolName: $0, accessibilityDescription: nil) }
            .first
        let glyph = NSImageView()
        glyph.image = symbol?.withSymbolConfiguration(.init(pointSize: 12, weight: .medium))
        glyph.contentTintColor = ZTheme.iconGlyphColor
        glyph.imageScaling = .scaleProportionallyDown  // wide symbols stay inside
        glyph.translatesAutoresizingMaskIntoConstraints = false
        square.addSubview(glyph)

        label.font = ZTheme.chromeFont(size: 13)
        label.lineBreakMode = .byTruncatingTail
        label.translatesAutoresizingMaskIntoConstraints = false
        addSubview(square)
        addSubview(label)

        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 30),
            square.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 6),
            square.centerYAnchor.constraint(equalTo: centerYAnchor),
            square.widthAnchor.constraint(equalToConstant: 22),
            square.heightAnchor.constraint(equalToConstant: 22),
            glyph.centerXAnchor.constraint(equalTo: square.centerXAnchor),
            glyph.centerYAnchor.constraint(equalTo: square.centerYAnchor),
            glyph.widthAnchor.constraint(lessThanOrEqualToConstant: 15),
            glyph.heightAnchor.constraint(lessThanOrEqualToConstant: 15),
            label.leadingAnchor.constraint(equalTo: square.trailingAnchor, constant: 9),
            label.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -6),
            label.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
        setAccessibilityLabel(tab.rawValue)
        updateColors()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    private func updateColors() {
        let theme = ZTheme.current
        layer?.backgroundColor = isSelected ? theme.bg3Color.cgColor
            : hovering ? theme.bg2Color.cgColor : NSColor.clear.cgColor
        label.textColor = isSelected ? theme.fgColor : theme.fg2Color
        setAccessibilityValue(isSelected ? "selected" : nil)
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeAlways],
                                       owner: self, userInfo: nil))
    }

    override func mouseEntered(with event: NSEvent) { hovering = true }
    override func mouseExited(with event: NSEvent) { hovering = false }
    override func mouseDown(with event: NSEvent) { onSelect() }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func accessibilityPerformPress() -> Bool { onSelect(); return true }
}

// MARK: - Accounts table

extension SettingsWindowController: NSTableViewDataSource, NSTableViewDelegate {

    func numberOfRows(in tableView: NSTableView) -> Int {
        tableView === accountsTable ? accountRows.count : 0
    }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        guard tableView === accountsTable, accountRows.indices.contains(row) else { return nil }
        return AccountRowView(account: accountRows[row])
    }

    func tableViewSelectionDidChange(_ notification: Notification) {
        guard (notification.object as? NSTableView) === accountsTable else { return }
        updateAccountButtons()
    }
}

/// One row of the Accounts table: identity dot, name, who it's signed in as,
/// and where it lives.
private final class AccountRowView: NSView {

    init(account: AgentAccount) {
        super.init(frame: .zero)
        let theme = ZTheme.current

        let dot = NSView()
        dot.wantsLayer = true
        dot.layer?.cornerRadius = 4
        // Palette-driven, so accounts and projects read as one colour system.
        dot.layer?.backgroundColor = (ZTheme.projectColor(id: account.colorID) ?? theme.fg3Color).cgColor
        dot.translatesAutoresizingMaskIntoConstraints = false

        // Named in the detail line below rather than shown as a logo.
        let agent = SpawnableAgent.byID(account.agentID)

        let name = NSTextField(labelWithString: account.name)
        name.font = ZTheme.chromeFont(size: 13, weight: .medium)
        name.textColor = theme.fgColor
        name.translatesAutoresizingMaskIntoConstraints = false

        // Whatever the last sign-in or Check reported. Never probed on render —
        // that would put a subprocess on the chrome's refresh path.
        // "Claude - warda@more.dev - More.dev": the harness, then who it is
        // signed in as. The directory rides the tooltip instead of the row —
        // it matters when something is wrong, not at a glance.
        var parts = [agent?.shortName].compactMap { $0 }
        if let email = account.lastKnownEmail {
            parts.append(email)
            if let org = account.lastKnownOrg { parts.append(org) }
        } else {
            parts.append("not signed in yet")
        }
        let detail = NSTextField(labelWithString: parts.joined(separator: " - "))
        detail.toolTip = account.directory
        detail.font = ZTheme.chromeFont(size: 11)
        detail.textColor = theme.fg3Color
        detail.lineBreakMode = .byTruncatingMiddle
        detail.translatesAutoresizingMaskIntoConstraints = false

        addSubview(dot)
        addSubview(name)
        addSubview(detail)
        NSLayoutConstraint.activate([
            dot.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 10),
            dot.centerYAnchor.constraint(equalTo: centerYAnchor),
            dot.widthAnchor.constraint(equalToConstant: 8),
            dot.heightAnchor.constraint(equalToConstant: 8),
            name.leadingAnchor.constraint(equalTo: dot.trailingAnchor, constant: 8),
            name.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            name.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -10),
            detail.leadingAnchor.constraint(equalTo: name.leadingAnchor),
            detail.topAnchor.constraint(equalTo: name.bottomAnchor, constant: 1),
            detail.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -10),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }
}
