// TerminalRuntime.swift
//
// Starts libghostty's process-wide runtime (`ghostty_init`) at a moment the
// app chooses, instead of whenever the first pane happens to be built.
//
// Why: `ghostty_init` calls `setlocale`, which holds a libc lock while it
// allocates. A `fork()` on another thread takes malloc's lock first and then
// waits for that libc lock, so the two deadlock. The embedded Tailscale node
// (Go) forks, and it used to start before the first pane: at boot, with the
// Mac under load, the window was wide enough and Zetty hung for good on its
// first launch after a power cut (2026-12-05, hang report: main thread in
// `__collate_load_tables` → `_xzm_fork_lock_wait`, Go thread in
// `libSystem_atfork_prepare`). Start this before anything that can fork.
//
// libghostty-spm keeps its initialiser private and runs it, once, from
// `TerminalController.init`; creating and releasing one controller is the
// public way to run it. `Ghostty.initializeRuntime()` is not used: it calls
// `ghostty_init` behind libghostty-spm's own once-guard, so the first pane
// would initialise the runtime a second time.

import Foundation

public enum TerminalRuntime {
    /// Runs `ghostty_init` now if no `TerminalController` has run it yet.
    /// Every process-environment change must already be made: libghostty
    /// copies `environ` once, here.
    @MainActor
    public static func start() {
        guard !started else { return }
        started = true
        _ = TerminalController()
    }

    @MainActor private static var started = false
}
