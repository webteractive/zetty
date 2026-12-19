// SurfaceRegistryTests.swift — Task 2
//
// Verifies SurfaceRegistry bookkeeping via the TerminalControlling protocol
// seam, so no real ghostty PTY/display is needed during unit tests.

import XCTest
@testable import ZettyGhostty
import GhosttyTerminal

// MARK: - Mocks

/// A lightweight stand-in that satisfies `TerminalControlling` without
/// touching libghostty.
final class MockTerminalController: TerminalControlling {}

/// A counting NSView subclass used to verify that the view factory is called
/// exactly once per live surface (and again after pruning).
final class CountingView: NSView {
    static var creationCount = 0
    override init(frame: NSRect) {
        CountingView.creationCount += 1
        super.init(frame: frame)
    }
    required init?(coder: NSCoder) { fatalError("not used in tests") }
}

// MARK: - Tests

/// `@MainActor` because `SurfaceRegistry` is `@MainActor` (its default
/// factory creates `TerminalController`, which requires the main actor).
@MainActor
final class SurfaceRegistryTests: XCTestCase {

    func testReusesControllerForSameSurfaceID() {
        let reg = SurfaceRegistry(
            controllerFactory: { _ in MockTerminalController() }
        )
        let s = Surface(workingDir: "/tmp")
        let a = reg.controller(for: s)
        let b = reg.controller(for: s)
        XCTAssertTrue(
            ObjectIdentifier(a as AnyObject) == ObjectIdentifier(b as AnyObject),
            "registry must return the same instance on second call"
        )
        XCTAssertEqual(reg.liveIDs, [s.id])
    }

    func testPruneTearsDownAbsentSurfaces() {
        let reg = SurfaceRegistry(
            controllerFactory: { _ in MockTerminalController() }
        )
        let s1 = Surface(workingDir: "/tmp")
        let s2 = Surface(workingDir: "/tmp")
        _ = reg.controller(for: s1)
        _ = reg.controller(for: s2)
        reg.prune(keeping: [s1.id])
        XCTAssertEqual(reg.liveIDs, [s1.id])
    }

    // MARK: - View-preservation invariant (Task 3)

    /// The central invariant of Task 3: `terminalView(for:)` must return the
    /// *same* NSView instance on every call for the same surface so that the
    /// live PTY (which lives inside the view) is never destroyed by a re-render.
    /// After `prune(keeping:[])` the old view is released and the next call
    /// must produce a *new* view (factory counter increments).
    func testTerminalViewIsPreservedAcrossRepeatedCalls() {
        CountingView.creationCount = 0
        let reg = SurfaceRegistry(
            controllerFactory: { _ in MockTerminalController() },
            viewFactory: { _, _ in (CountingView(frame: .zero), nil) }
        )
        let s = Surface(workingDir: "/tmp")

        // First call creates one view.
        let v1 = reg.terminalView(for: s)
        XCTAssertEqual(CountingView.creationCount, 1, "factory should be called exactly once on first access")

        // Repeated call must return the identical object — not a new one.
        let v2 = reg.terminalView(for: s)
        XCTAssertTrue(v1 === v2, "registry must return the same NSView instance on repeated calls for the same surface")
        XCTAssertEqual(CountingView.creationCount, 1, "factory must not be called again for an already-registered surface")

        // After pruning, the next call must create a fresh view.
        reg.prune(keeping: [])
        _ = reg.terminalView(for: s)
        XCTAssertEqual(CountingView.creationCount, 2, "factory must create a new view after the old one was pruned")
    }

    // MARK: - Liveness means a surface, not a view

    /// A registry whose terminal views are real `AppTerminalView`s but are
    /// never put in a window, so libghostty never creates their surface —
    /// what `zetty scratch --focus` produced with the tile grid up.
    private func registryWithTerminalViews(
        surfaceAttached: @escaping @MainActor (TerminalViewPair) -> Bool = SurfaceRegistry.hasSurface
    ) -> SurfaceRegistry {
        SurfaceRegistry(
            controllerFactory: { _ in MockTerminalController() },
            viewFactory: { _, _ in (AppTerminalView(frame: NSRect(x: 0, y: 0, width: 720, height: 480)), nil) },
            surfaceAttached: surfaceAttached
        )
    }

    /// libghostty builds a surface, and starts the pane's command, at the
    /// size the view has when it enters a window, and waits for a real size
    /// when it has none. A placeholder frame started every new pane at 65×19
    /// before layout gave it its real size, and Claude Code, drawn at 65
    /// columns, then missed the resize (hydra on the mini, 2026-11-17).
    func testANewTerminalViewWaitsForItsRealSize() {
        XCTAssertEqual(SurfaceRegistry.newTerminalFrame.size, .zero)
    }

    func testATerminalViewWithNoSurfaceIsNotLive() {
        let reg = registryWithTerminalViews()
        let s = Surface(workingDir: "/tmp")
        _ = reg.terminalView(for: s)
        XCTAssertTrue(reg.hasTerminalView(s.id), "the view exists")
        XCTAssertFalse(reg.isLive(s.id), "a view with no surface cannot take input, so it is not live")
        XCTAssertFalse(reg.sendText("echo hi\r", to: s))
    }

    func testIsLiveOnceTheSurfaceExists() {
        let reg = registryWithTerminalViews(surfaceAttached: { _ in true })
        let s = Surface(workingDir: "/tmp")
        XCTAssertFalse(reg.isLive(s.id), "no pair yet")
        XCTAssertFalse(reg.hasTerminalView(s.id))
        _ = reg.terminalView(for: s)
        XCTAssertTrue(reg.isLive(s.id))
        XCTAssertTrue(reg.hasTerminalView(s.id))
    }

    func testANonTerminalViewIsNeverLive() {
        let reg = SurfaceRegistry(
            controllerFactory: { _ in MockTerminalController() },
            viewFactory: { _, _ in (CountingView(frame: .zero), nil) },
            surfaceAttached: { _ in true }
        )
        let s = Surface(workingDir: "/tmp")
        _ = reg.terminalView(for: s)
        XCTAssertFalse(reg.hasTerminalView(s.id))
        XCTAssertFalse(reg.isLive(s.id))
    }

    func testNewSurfaceAfterPruneGetsNewController() {
        let reg = SurfaceRegistry(
            controllerFactory: { _ in MockTerminalController() }
        )
        let s = Surface(workingDir: "/tmp")
        let first = reg.controller(for: s)
        reg.prune(keeping: [])
        // After pruning the registry is empty, so the next call creates a new one.
        let second = reg.controller(for: s)
        XCTAssertFalse(
            ObjectIdentifier(first as AnyObject) == ObjectIdentifier(second as AnyObject),
            "pruned entry must not be reused"
        )
    }
}

// MARK: - Server panes

/// A pane fed by the host (a server pane) has no program of libghostty's
/// own: it gets the in-memory backend and never the `command` (a zmx attach)
/// other panes launch.
@MainActor
final class SurfaceRegistryBackendTests: XCTestCase {
    func testASurfaceWithABackendGetsNoCommand() throws {
        let reg = SurfaceRegistry(
            controllerFactory: { _ in MockTerminalController() },
            viewFactory: { _, _ in (AppTerminalView(frame: .zero), nil) }
        )
        let server = Surface(workingDir: "/tmp/srv")
        let local = Surface(workingDir: "/tmp")
        let session = InMemoryTerminalSession(write: { _ in }, resize: { _ in })
        var asked: [UUID] = []
        reg.surfaceCommand = { asked.append($0.id); return "zmx attach x" }
        reg.surfaceEnvironment = { asked.append($0.id); return ["A": "1"] }
        reg.surfaceBackend = { $0.id == server.id ? .inMemory(session) : nil }

        let serverView = try XCTUnwrap(reg.terminalView(for: server) as? TerminalView)
        let localView = try XCTUnwrap(reg.terminalView(for: local) as? TerminalView)

        if case .inMemory = serverView.configuration.backend {} else {
            XCTFail("a server pane uses the in-memory backend")
        }
        XCTAssertEqual(serverView.configuration.workingDirectory, "/tmp/srv")
        if case .inMemory = localView.configuration.backend {
            XCTFail("another pane keeps the view's own backend")
        }
        XCTAssertFalse(asked.contains(server.id), "no command or env is asked for a server pane")
        XCTAssertEqual(asked.filter { $0 == local.id }.count, 2)
    }
}
