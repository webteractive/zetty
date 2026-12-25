// SurfaceRegistry.swift — Task 2 / Task 3
//
// Maps each `Surface.id` (UUID) to a persistent pair of (TerminalController,
// TerminalView) so that re-renders never recreate a live terminal.
//
// Session ownership: the PTY session lives inside `TerminalView`
// (AppTerminalView), specifically in its embedded `TerminalSurfaceCoordinator`
// which holds the `TerminalSurface` (real libghostty surface + PTY).
// `TerminalController` only owns the ghostty app/config lifecycle; it does NOT
// hold the PTY.  Therefore both the view AND the controller must be persisted
// — the registry stores a `TerminalViewPair` keyed by `Surface.id`.
//
// Design note — protocol seam:
//   `TerminalController` (from GhosttyTerminal) is @MainActor and calls
//   `ghostty_init` during `init`, which requires a display/PTY context.
//   Instantiating it in a headless test process would crash.  Rather than
//   force-wrapping the concrete type, `SurfaceRegistry` is parameterised over
//   the `TerminalControlling` protocol, so tests can inject a lightweight mock
//   via `controllerFactory`.  Production code uses the default factory, which
//   creates a real `TerminalController`.
//
//   Because `TerminalController` is @MainActor, `SurfaceRegistry` is also
//   @MainActor so that the default factory closure runs on the main actor and
//   Swift's strict concurrency checks are satisfied.

import AppKit
import Combine
import Foundation
import GhosttyTerminal
import ZettyCore

// MARK: - Protocol seam

/// The minimal interface `SurfaceRegistry` requires of a terminal controller.
///
/// `TerminalController` (from GhosttyTerminal) conforms to this protocol via
/// a retroactive conformance below, so callers that already hold a
/// `TerminalController` can use it anywhere a `TerminalControlling` is expected
/// without casting.
public protocol TerminalControlling: AnyObject {}

extension TerminalController: TerminalControlling {}

// MARK: - TerminalViewPair

/// A retained pair of controller + view (+ observable state) for one logical surface.
///
/// The **view** is the persistent unit: it owns the `TerminalSurfaceCoordinator`
/// which holds the live `TerminalSurface` (PTY).  The controller is stored here
/// so callers that only need the controller (e.g. tests) can access it without
/// the view.  `viewState` is the `ObservableObject` delegate that receives live
/// title/workingDirectory callbacks from the terminal and publishes them via
/// Combine.
public struct TerminalViewPair {
    public let controller: any TerminalControlling
    /// The persistent `NSView` that renders this terminal (AppTerminalView).
    public let view: NSView
    /// Observable state bound to this surface's terminal via its delegate.
    /// `nil` only in tests that inject a non-`TerminalController` mock.
    ///
    /// IMPORTANT: this field is the SOLE strong owner of the state — the
    /// terminal view's `delegate` slot (where it's also set) is `weak`. If this
    /// reference is dropped, the live title/workingDirectory subscription dies
    /// silently. Keep the pair (and thus `viewState`) retained for the surface's lifetime.
    public let viewState: TerminalViewState?
    /// Forwards the view's delegate callbacks to `viewState` and passes the
    /// agent-relevant ones on (`SurfaceRegistry.onTerminalSignal`). Its only
    /// strong owner, like `viewState`: the view's delegate slot is weak.
    public let delegateProxy: TerminalDelegateProxy?

    public init(controller: any TerminalControlling, view: NSView, viewState: TerminalViewState?,
                delegateProxy: TerminalDelegateProxy? = nil) {
        self.controller = controller
        self.view = view
        self.viewState = viewState
        self.delegateProxy = delegateProxy
    }
}

// MARK: - SurfaceRegistry

/// Stores a `TerminalViewPair` for every live `Surface`, keyed by
/// `Surface.id`.  Callers obtain the view for a surface via
/// `terminalView(for:)` — if one already exists it is returned unchanged;
/// otherwise a new one is created via the factories and stored.
///
/// The `controller(for:)` method is kept for backward-compatibility with
/// existing tests and callers that only need the controller.
///
/// Call `prune(keeping:)` after each layout pass to tear down pairs whose
/// surfaces have been removed.
///
/// `SurfaceRegistry` is `@MainActor` because the default factories create a
/// `TerminalController` and a `TerminalView`, which are themselves `@MainActor`.
@MainActor
public final class SurfaceRegistry {

    // MARK: - Storage

    private var pairs: [UUID: TerminalViewPair] = [:]
    /// Combine cancellables keyed by surface ID — one per retained surface title subscription.
    private var cancellables: [UUID: AnyCancellable] = [:]

    // MARK: - Change callback

    /// Called on the main actor whenever any live surface's title or working
    /// directory changes.  The `UUID` is the surface ID that changed.
    /// `TerminalViewController` installs this closure to trigger a tab-bar refresh.
    public var onTitleChange: ((UUID) -> Void)?

    /// Called on the main actor when a live pane's terminal reports a desktop
    /// notification, progress, a finished command or a bell. Only the main
    /// workspace's registry sets it; a remote project's leaves it nil, so a
    /// pane served by another Mac never drives this Mac's state.
    public var onTerminalSignal: ((UUID, TerminalSignal) -> Void)?

    /// The terminal color theme applied to every controller as it is created.
    /// Set by the app layer from the active `ZTheme` so the terminal surface
    /// matches the app chrome.  Must be assigned before the first
    /// `terminalView(for:)` call to take effect on the initial panes.
    public var terminalTheme: TerminalTheme?

    /// Per-session ghostty configuration overrides (from the user's
    /// `ghostty.*` passthrough directives), applied to every controller as it is
    /// created.  Assign before the first `terminalView(for:)` call.
    public var terminalConfiguration: TerminalConfiguration?

    /// When set, supplies the ghostty `command` a surface's pane should launch
    /// instead of the default shell (e.g. `zmx attach zetty-xxxx` for session
    /// preservation). Consulted once, at surface creation; nil → default shell.
    public var surfaceCommand: ((Surface) -> String?)?

    /// When set and non-nil for a surface, its terminal is fed by the host
    /// (a pane on Zetty's own server, `.inMemory`) instead of a program
    /// libghostty spawns: `surfaceCommand` and `surfaceEnvironment` are not
    /// consulted for it, since there is no child to give them to. Consulted
    /// once, at surface creation.
    public var surfaceBackend: ((Surface) -> TerminalSessionBackend?)?

    /// When set, supplies environment variables for a surface's pane (e.g.
    /// per-project env). Injected as repeated ghostty `env` directives at
    /// surface creation; nil/empty → nothing added.
    public var surfaceEnvironment: ((Surface) -> [String: String]?)?

    /// Called when libghostty rejected a surface's merged configuration and the
    /// pane fell back to Zetty's own directives only (the user's passthrough
    /// contains a directive ghostty won't accept). Carries ghostty's own
    /// diagnostic when it reported one. The app layer surfaces this so a bad key
    /// is visible instead of silently changing pane behavior.
    public var onConfigurationRejected: ((String?) -> Void)?

    /// Called with the surface IDs removed by `prune(keeping:)` — the app layer
    /// uses this to kill those surfaces' persistent sessions on explicit close
    /// (app quit never prunes, so quit leaves sessions running).
    public var onSurfacesRemoved: (([UUID]) -> Void)?

    // MARK: - Factories

    /// Closure used to create a new controller for a surface that has no
    /// entry yet.  Defaults to `TerminalController()` (the real ghostty
    /// implementation).  Override in tests to inject a mock.
    private let controllerFactory: @MainActor (Surface) -> any TerminalControlling

    /// Closure used to create a new `NSView` (AppTerminalView) for a surface.
    /// Receives the controller so it can be wired up immediately.
    /// Defaults to creating a properly-configured `TerminalView` with `.exec` backend.
    private let viewFactory: @MainActor (Surface, any TerminalControlling) -> (NSView, TerminalViewState?)

    /// Whether a pair's terminal has a libghostty surface behind it. Injectable
    /// because a unit test cannot create a real surface (that needs a window);
    /// production always uses `hasSurface`.
    private let surfaceAttached: @MainActor (TerminalViewPair) -> Bool

    /// The frame a new terminal view starts with: none. libghostty builds
    /// the surface, and starts the pane's command (its zmx attach), at the
    /// size the view has when it enters a window, and waits for a real size
    /// when it has none. A placeholder 720x480 started every new pane at
    /// 65x19 until layout ran, and Claude Code, drawn at 65 columns in that
    /// moment, missed the resize to the pane's real size right after (hydra
    /// on the mini, 2026-11-17). Whoever puts the view in a window lays it
    /// out at once (`TerminalViewController.rebuildSurfaceNodeView`), or
    /// gives it a size first (`spawnOffscreen`).
    public static let newTerminalFrame = NSRect.zero

    // MARK: - Init

    public init(
        controllerFactory: @escaping @MainActor (Surface) -> any TerminalControlling = { _ in
            TerminalController()
        },
        viewFactory: @escaping @MainActor (Surface, any TerminalControlling) -> (NSView, TerminalViewState?) = { surface, ctrl in
            let v = TerminalView(frame: SurfaceRegistry.newTerminalFrame)
            // The default controllerFactory always produces a real `TerminalController`,
            // so this cast succeeds in production.  A test that injects a non-
            // TerminalController mock will hit the else-branch and leave `v.controller`
            // unconfigured — that is intentional and acceptable for headless tests
            // (the mock never calls into libghostty, so the unconfigured view is fine).
            // Do NOT replace this with a fatalError; the no-op path is relied upon by
            // tests that only care about view identity, not controller wiring.
            var state: TerminalViewState? = nil
            if let tc = ctrl as? TerminalController {
                v.controller = tc
                // Create a TerminalViewState backed by the same controller and wire
                // it as the view's delegate so it receives title/workingDirectory callbacks.
                let s = TerminalViewState(controller: tc)
                v.delegate = s
                state = s
            }
            // Spawn the shell in the surface's working directory (e.g. the project
            // folder) — without this, .exec always starts in the app's cwd.
            v.configuration = TerminalSurfaceOptions(backend: .exec, workingDirectory: surface.workingDir)
            v.translatesAutoresizingMaskIntoConstraints = false
            return (v, state)
        },
        surfaceAttached: @escaping @MainActor (TerminalViewPair) -> Bool = SurfaceRegistry.hasSurface
    ) {
        self.controllerFactory = controllerFactory
        self.viewFactory = viewFactory
        self.surfaceAttached = surfaceAttached
    }

    /// Whether libghostty has created the pair's surface — the default
    /// `surfaceAttached`. `TerminalViewState.surface` is set when the surface
    /// attaches and cleared when it is freed, and it is the one public view of
    /// it (`AppTerminalView.surface` is internal to libghostty-spm).
    public static func hasSurface(_ pair: TerminalViewPair) -> Bool {
        pair.viewState?.surface != nil
    }

    // MARK: - Public API

    /// Returns the persistent controller for `surface`, creating a pair if
    /// this is the first call for that `surface.id`.
    @discardableResult
    public func controller(for surface: Surface) -> any TerminalControlling {
        pair(for: surface).controller
    }

    /// Returns the persistent `NSView` (AppTerminalView) for `surface`,
    /// creating a pair if this is the first call for that `surface.id`.
    ///
    /// The returned view must be embedded directly into the view hierarchy;
    /// it must not be recreated on subsequent calls — the PTY session lives
    /// inside it and must be preserved across re-renders.
    public func terminalView(for surface: Surface) -> NSView {
        pair(for: surface).view
    }

    /// Injects raw UTF-8 into a surface's pty as synthetic input (control
    /// socket / CLI `send`). Returns false when the pane is not live — no
    /// terminal view yet (a background tab whose pane never spawned), or a view
    /// libghostty never gave a surface (one never put in a window).
    ///
    /// Delivered via ghostty's `text:` binding action (raw pty write) — NOT
    /// `sendText`/`ghostty_surface_text`, whose paste semantics wrap the
    /// payload in bracketed-paste framing whenever the foreground program
    /// enables it (zsh prompts, TUIs), turning `\r` and control keys into
    /// inert pasted characters instead of input.
    @discardableResult
    public func sendText(_ text: String, to surface: Surface) -> Bool {
        guard let view = liveView(surface.id) else { return false }
        return view.performBindingAction(GhosttyTextAction.encode(text))
    }

    /// Whether a pane can take input: it has a terminal view AND libghostty has
    /// created that view's surface. `sendText` guards on exactly this
    /// (`liveView`), so a caller reporting liveness (CLI `status`'s `live`
    /// field) can never disagree with whether a send lands.
    ///
    /// The view alone is not enough, and treating it as enough was a real bug:
    /// libghostty creates the surface only once the view is in a window with a
    /// non-zero size. A view created but never shown — `scratch --focus` with
    /// the tile grid up made one — reported live while every send to it
    /// failed with "has no live terminal".
    public func isLive(_ id: UUID) -> Bool {
        liveView(id) != nil
    }

    /// Whether the pane has a terminal view, surface or not. This is what the
    /// tile spawn queue needs: it creates the view and the grid then shows it,
    /// which is what creates the surface. Use `isLive` for "can it take input".
    public func hasTerminalView(_ id: UUID) -> Bool {
        pairs[id]?.view is AppTerminalView
    }

    /// The surface's view if one was built, never building one.
    public func existingView(_ id: UUID) -> NSView? {
        pairs[id]?.view
    }

    private func liveView(_ id: UUID) -> AppTerminalView? {
        guard let pair = pairs[id], let view = pair.view as? AppTerminalView,
              surfaceAttached(pair) else { return nil }
        return view
    }

    /// Returns the live terminal title for a surface's focused pane, or `nil`
    /// if the surface has no entry yet, no state was created for it, or the
    /// terminal hasn't reported a title (the state's initial value is "", not
    /// nil — callers rely on nil to fall back to the persisted title).
    public func title(for surface: Surface) -> String? {
        guard let title = pairs[surface.id]?.viewState?.title, !title.isEmpty else { return nil }
        return title
    }

    /// Returns the live working directory for a surface's focused pane, or `nil`
    /// if the surface has no entry yet or no state was created for it.
    public func workingDirectory(for surface: Surface) -> String? {
        pairs[surface.id]?.viewState?.workingDirectory
    }

    /// The live `AppTerminalView` for a surface ID, or nil when the pane has
    /// no entry yet. Used by the copy-mode controller to drive binding
    /// actions and synthetic selection on the focused pane.
    public func appTerminalView(for id: UUID) -> AppTerminalView? {
        pairs[id]?.view as? AppTerminalView
    }

    /// The observable view state (grid metrics, focus, title) for a surface
    /// ID, or nil when no state was created (mock-injected tests).
    public func viewState(for id: UUID) -> TerminalViewState? {
        pairs[id]?.viewState
    }

    /// Drains these surfaces' app mailboxes (`ghostty_app_tick` on each one's
    /// controller; every pair has its own app). libghostty-spm stops ticking a
    /// DETACHED surface, and a closed pane held for teardown is detached, so
    /// its own messages (scrollbar updates while output floods, child-exit)
    /// can fill the 64-slot queue; its threads then block pushing `.forever`,
    /// and `ghostty_surface_free` joins them on the main thread for good
    /// (ghostty-org/ghostty#14245). Ticking explicitly keeps room in the queue.
    public func drainMailboxes(of ids: Set<UUID>) {
        for id in ids {
            (pairs[id]?.controller as? TerminalController)?.tick()
        }
    }

    /// Re-applies `theme` to every LIVE terminal controller and stores it as the
    /// theme for future surfaces. Called when the color scheme changes at runtime
    /// (e.g. the OS toggled appearance in `system` mode) so open panes recolor in
    /// place without being recreated.
    public func reapplyTerminalTheme(_ theme: TerminalTheme) {
        terminalTheme = theme
        for pair in pairs.values {
            if let tc = pair.controller as? TerminalController {
                tc.setTheme(theme)
            }
        }
    }

    /// Re-applies `config` (ghostty passthrough overrides) to every LIVE
    /// controller and stores it for future surfaces. Called on config reload.
    /// A `nil` config clears overrides (empty configuration).
    public func reapplyTerminalConfiguration(_ config: TerminalConfiguration?) {
        terminalConfiguration = config
        let applied = config ?? TerminalConfiguration()
        for pair in pairs.values {
            if let tc = pair.controller as? TerminalController {
                tc.setTerminalConfiguration(applied)
            }
        }
    }

    /// Removes every pair whose id is not in `ids`, allowing them to be
    /// deallocated (which tears down the PTY and ghostty surface).
    public func prune(keeping ids: Set<UUID>) {
        let removed = pairs.keys.filter { !ids.contains($0) }
        guard !removed.isEmpty else { return }
        for id in removed { cancellables[id] = nil }
        pairs = pairs.filter { ids.contains($0.key) }
        onSurfacesRemoved?(removed)
    }

    /// The set of surface IDs that currently have a live pair.
    public var liveIDs: Set<UUID> {
        Set(pairs.keys)
    }

    /// Walks `view`'s superview chain and returns the surface UUID whose
    /// persistent terminal view is `view` or an ancestor of `view`.
    ///
    /// Used by `TerminalViewController` to map a first-responder change back to
    /// a `Surface.id` without relying on `AppTerminalView.onFocusChange` (which
    /// is `internal` to the GhosttyTerminal module).
    public func surfaceID(containing view: NSView) -> UUID? {
        var current: NSView? = view
        while let v = current {
            if let id = pairs.first(where: { $0.value.view === v })?.key {
                return id
            }
            current = v.superview
        }
        return nil
    }

    // MARK: - Private

    private func pair(for surface: Surface) -> TerminalViewPair {
        if let existing = pairs[surface.id] {
            return existing
        }
        let ctrl = controllerFactory(surface)
        // A host-fed pane has no child: no command, no env for it.
        let backend = surfaceBackend?(surface)
        let command = backend == nil ? surfaceCommand?(surface) : nil
        // Sanitized at the boundary: a value libghostty rejects would free
        // the WHOLE config (see EnvDirective), and rung 2 below re-applies
        // our own env, so a bad pair would poison that rung too. Dropping
        // one variable is always cheaper than losing `command`.
        let environment = backend == nil
            ? EnvDirective.sanitized(surfaceEnvironment?(surface) ?? [:]) : [:]
        if let tc = ctrl as? TerminalController {
            // Apply the app's terminal theme before the surface renders so the very
            // first frame is already in-palette (no flash of default colors).
            if let theme = terminalTheme { tc.setTheme(theme) }
            // Merge the shared passthrough config with this surface's launch
            // command (session preservation) and env vars (per-project
            // settings), when any is present.
            if terminalConfiguration != nil || command != nil || !environment.isEmpty {
                // Zetty's own per-surface directives. Env keys are sorted for a
                // deterministic config; ghostty's `env` directive repeats, one
                // KEY=VALUE per line.
                func addingZettyDirectives(
                    to base: TerminalConfiguration,
                    includeEnvironment: Bool = true
                ) -> TerminalConfiguration {
                    var merged = base
                    if let command { merged = merged.custom("command", command) }
                    guard includeEnvironment else { return merged }
                    for key in environment.keys.sorted() {
                        merged = merged.custom("env", "\(key)=\(environment[key]!)")
                    }
                    return merged
                }

                let config = addingZettyDirectives(to: terminalConfiguration ?? TerminalConfiguration())
                // libghostty validates all-or-nothing: ONE key it rejects frees
                // the whole config, so a single bad directive in the user's
                // passthrough silently drops `command` and the pane launches a
                // plain shell instead of attaching its preserved zmx session.
                //
                // Hence a LADDER, each rung dropping the next-most-expendable
                // thing, because `command` is the only one whose loss strands a
                // preserved session:
                //   1. everything (user passthrough + command + env)
                //   2. Zetty's own directives only  — a bad user config is out
                //   3. command only                 — a bad env value is out
                // Rung 3 is what makes "the pane always reattaches" true no
                // matter what the other two carry.
                //
                // `setTerminalConfiguration` also returns false for a config
                // equal to the controller's current one, so compare first —
                // otherwise a no-op would be reported as a rejection.
                if config != tc.terminalConfiguration, !tc.setTerminalConfiguration(config) {
                    // Rung 2: re-apply Zetty's own directives alone so
                    // preservation survives a bad user config.
                    var recovered = false
                    if command != nil || !environment.isEmpty {
                        recovered = tc.setTerminalConfiguration(
                            addingZettyDirectives(to: TerminalConfiguration()))
                    }
                    // Rung 3: env is expendable, `command` is not.
                    if !recovered, command != nil, !environment.isEmpty {
                        tc.setTerminalConfiguration(
                            addingZettyDirectives(to: TerminalConfiguration(),
                                                  includeEnvironment: false))
                    }
                    // Report even when there was nothing of ours to re-apply:
                    // the user's passthrough is inert either way, and silence is
                    // what made this failure mode so expensive to find.
                    onConfigurationRejected?(tc.lastConfigurationIssue)
                }
            }
        }
        let (view, state) = viewFactory(surface, ctrl)
        if let backend, let terminal = view as? TerminalView {
            terminal.configuration = TerminalSurfaceOptions(backend: backend, workingDirectory: surface.workingDir)
        }
        // Put the proxy in front of the state, so signals the state doesn't
        // publish (progress) or that shouldn't wake the chrome on their own
        // reach `onTerminalSignal` instead of the title subscription.
        var proxy: TerminalDelegateProxy?
        if let state, let terminal = view as? TerminalView {
            let forwarder = TerminalDelegateProxy(state: state)
            let id = surface.id
            forwarder.onSignal = { [weak self] signal in self?.onTerminalSignal?(id, signal) }
            terminal.delegate = forwarder
            proxy = forwarder
        }
        let pair = TerminalViewPair(controller: ctrl, view: view, viewState: state, delegateProxy: proxy)
        pairs[surface.id] = pair

        // Notify on title + workingDirectory changes ONLY (not every @Published
        // property on the state — bell/focus/exit-code changes shouldn't trigger a
        // tab-bar refresh). combineLatest fires once on subscribe, then on either change.
        //
        // `removeDuplicates` matters because combineLatest re-emits when EITHER
        // publisher fires, so a pane that republishes an unchanged cwd (or an
        // unchanged title) used to wake the whole chrome for nothing. It does
        // not stop a genuinely animating title — agent CLIs spin a glyph in
        // theirs — so the receiver still has to coalesce; see
        // `TerminalViewController.setNeedsChromeRefresh`.
        //
        // The first value always passes (nothing to compare against), so this
        // stays a reliable per-pane one-shot hook for the subscribe emission.
        if let state {
            let id = surface.id
            cancellables[id] = state.$title
                .combineLatest(state.$workingDirectory)
                .removeDuplicates { $0 == $1 }
                .receive(on: DispatchQueue.main)
                .sink { [weak self] _ in
                    self?.onTitleChange?(id)
                }
        }

        return pair
    }
}
