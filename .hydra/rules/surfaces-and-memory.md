---
paths:
    - "App/Sources/ZettyGhostty/**"
    - "App/Sources/App/ProcessFootprint.swift"
    - "Sources/ZettyCore/Session/BackgroundPanePolicy.swift"
triggers:
    - "investigating a memory or leak report"
    - "adding a pane close path or changing when surfaces are freed"
    - "changing hibernation or registry prune"
---

# Surfaces, memory and session lifetime

> Split out of `CLAUDE.md` / `AGENTS.md` (which stay under the agent context
> limit). This file is authoritative: edit it here, then run `hydra sync`.

## Never change the process environment after the first pane

`ghostty_init` (run once, by the first `TerminalController`) copies the
`environ` pointer and its length, and libghostty walks that copy for every
pane it builds later (`Surface.init` building the child environment,
`ghostty_config_finalize`). A `setenv`/`unsetenv`/`putenv` afterwards can
make libc move or shrink the array, and the next pane reads freed memory.

- **Measured, 2026-11-13.** The laptop crashed in `ghostty_surface_new`
  (SIGSEGV at 0x17) two seconds after a restart-recovery relaunch: the
  embedded Tailscale node's `zt_start` set three `TS_*` variables on a
  background queue while the first pane was being built. Turning the Claude
  mod off and reloading crashed every time, from `unsetenv`. Whether the
  Tailscale race crashes depends on heap layout, so it can run for hours
  first.
- **Where changes may happen:** `main.swift` before `NSApplication` runs
  (`LaunchEnvironment.clearInherited`, `TERMINFO_DIRS`), and
  `applicationDidFinishLaunching` before `TerminalRuntime.start()`
  (`ZETTY`, the first `ModInstaller.applyEnvironment`). Anything that changes
  after that, on reload or when a feature turns on, goes to panes through
  `surfaceEnvironmentProvider`.
- **Go code counts:** with cgo, `os.Setenv` and `envknob.Setenv` call libc
  `setenv`. The app linked Tailscale's Go node until 2026-12-26 (its
  `zt_prepare_env` ran in `main.swift`); now only zettyd links it, which
  calls it first thing in its own `main`.
- **`ghostty_init` ran before the app's Tailscale node started**
  (`TerminalRuntime.start()`, just before `applyRemoteConfig()`), not when
  the first pane is built; the app has no Go code since 2026-12-26, but the
  order stays. `ghostty_init` calls `setlocale`, which holds a
  libc lock while it allocates; a Go `fork()` on another thread takes
  malloc's lock and then waits for that one, and the two deadlock. On
  2026-12-05 the first launch after a power cut hung for good this way (the
  Mac under load at boot widened the window; hang report: main thread in
  `__collate_load_tables` → `_xzm_fork_lock_wait`, a Go thread in
  `libSystem_atfork_prepare`). libghostty-spm keeps its initialiser private,
  so `start()` creates and releases one `TerminalController`; never call
  `Ghostty.initializeRuntime()` for this, it would run `ghostty_init` a
  second time. Every environment change must come before it. Log line:
  `ghostty: runtime started`, before `tailscale: tsnet starting`.
- **Regression check** in the isolated test app: launch with
  `zetty-claude-mod = true`, change it to `false`, `iz reload`, then
  `iz new-tab`. Before the fix the app died in the reload.

## Memory profile: the floor is GPU, not the heap

Measured across 5 → 37 live panes (34 projects awake), footprint is
**~110 MB fixed + ~37 MB per LIVE pane**, and **86% of it is graphics**
(`IOSurface` + `IOAccelerator` — libghostty's per-surface Metal render target
and glyph atlas). 5 panes ≈ 293 MB; 37 panes ≈ 1486 MB. The Swift heap is a
rounding error by comparison (~3.3 MB/pane).

Consequences worth knowing before chasing a "memory leak" report:

- **A big number is usually just awake projects.** ~1 GB ≈ 24 awake projects.
  Confirm with `footprint -p <pid>` and count live panes before assuming a leak;
  a real leak shows up as a *monotonic* `heap` class count, not a large total.
- **Waking a project spawns its pane immediately** — it is not lazy, so `wake`
  costs a full pane's GPU allocation up front.
- **It all releases.** Re-hibernating returned `IOSurface` to exactly its prior
  155 MB / 15 regions, so hibernation is currently the ONLY lever on this floor.
- CPU is unaffected by pane count now: 37 live panes with agents running held
  at 3.5%, versus 98% for 11 panes before the coalescing fix.

## Session lifetime = model ownership (never registry teardown)

**`registry.prune` frees GPU surfaces. It does NOT end sessions.** These were
once the same event (`onSurfacesRemoved` was wired straight to
`onSurfacesClosed`) and that was wrong in both directions:

- A pane closed before it was ever viewed had **no pair to prune**, so
  `onSurfacesRemoved` never fired and its zmx session leaked forever — a rogue
  shell surviving until the next launch's reap. The CLI close path had a manual
  workaround (`onSurfacesClosed?([id])`, "prune misses never-spawned panes");
  the two GUI paths (⌘W and the per-pane ×) did not.
- Freeing a background project's surfaces to reclaim memory was impossible
  without killing its shells.

The guarantee is now **`reconcileSessions()`**: it kills every `zetty-*` session
no surface in `WorkspaceModel.sessionOwnerSurfaceIDs` owns, and sweeps orphaned
`<uuid>.cwd` files in the same pass — that diff spans hibernated projects so a
dormant pane keeps its cwd file. It ALSO ends every session a HIBERNATED
project still has (`endLeftoverSessionsOfHibernatedProjects`): a hibernated
project owns no sessions. That includes a server pane's (`ServerPanes.leftovers`,
from the holders' files while `zetty-server` is on): hibernate forgot its
route, so it is registered again and the teardown ends it through the server. Those go through `runTeardown` like hibernation
itself — marked in `surfacesAwaitingTeardown`, killed, then released — so a
wake landing mid-kill is queued instead of reattaching to a dying session, and
panes already in a teardown are skipped so the grace period's `exit` is not
pre-empted by a kill. It is
idempotent and costs one `zmx list`, so it runs debounced from
`rebuildSurfaceNodeView` (every structural change funnels through there) plus a
300s backstop. `onSurfacesClosed` remains only as the *fast* path. Adding a new
close path therefore cannot leak a session — that was the point of moving it.

## Closing a pane: end its session, drain, THEN free

Freeing a surface is `ghostty_surface_free`, which joins the surface's io
thread on the MAIN thread. Two ways that join never returns, both seen
2026-10-06 closing a busy pane:

1. **The child cannot exit.** Freeing stops the pty being drained; a
   `zmx attach` client mid-write (a TUI streaming output) blocks in the full
   pty and never exits, and `Subprocess.stop` waits for it forever. Ghostty's
   own `killpg` gets EPERM against the `/usr/bin/login` wrapper, so its
   SIGHUP never lands. The 2026-09-18 scratch fix assumed a preserved
   pane's attach client always dies cleanly — only when it is not writing.
2. **A thread cannot push.** Each pane has its own ghostty app whose mailbox
   is 64 slots, drained only by `ghostty_app_tick` on main. libghostty-spm
   stops ticking a DETACHED surface or a backgrounded app; the surface's
   threads push `.forever` (titles, scrollbar updates while output floods,
   `child_exited`), so a full mailbox blocks them, and the join waits on
   them. Upstream: ghostty-org/ghostty#14245, fix PR #14444 not merged as of
   libghostty-spm `2.2.2026100501` — bumping does not fix it.

So every prune goes through `pruneRegistry`: `SurfaceTeardownGate` names the
surfaces leaving the layout, they are HELD in `surfacesAwaitingTeardown`
(still attached to their pty, so it keeps draining), `ZmxRunner.endSessions`
kills their sessions, then `drainThenRelease` ticks their mailboxes
(`SurfaceRegistry.drainMailboxes`) for `SurfaceTeardownGate.drainDuration`
before releasing them, and `pruneRegistry` drains once more right before the
free. `surfacesReleasedFromTeardown` keeps the releasing rebuild from holding
them again. A session that never ends leaves its surface held — a leak, never
a freeze. **Do not free a surface any other way**, and never call
`ghostty_surface_free` off main (`closeSurface` mutates the app's surface
list that main's tick reads).

Cause 2 was reasoned from upstream's diagnosis and the wrapper's own comment,
not reproduced: an isolated test instance (`CFFIXED_USER_HOME` + `ZMX_DIR`,
short `/tmp` symlinks for the socket path limit) never froze on the old build
either, while Glen's real instance froze twice. Test a teardown change in
such an instance, never by force-closing panes in the real one.

## Freeing background panes' pixels

`free-background-panes-after = <duration|off>` remains a reserved, parsed, and
rendered key, but automatic background-surface release is temporarily disabled.
Destroying a live preserved surface can block inside libghostty's synchronous
subprocess teardown (`ghostty_surface_free` → `pthread_join`); because AppKit
owns the surface and releases it on the main thread, that freezes the entire app.

Until teardown can be made non-blocking safely, `rebuildSurfaceNodeView` keeps
every live surface belonging to an awake project attached by pruning against
`allSurfaceIDs`.
Manual hibernation still frees a project's surfaces after ending its sessions
— and now strictly AFTER. `hibernateProject` marks the project dormant at once
(so the sidebar, CLI and `zetty status` agree immediately) but, with zmx, hands
a `ZmxRunner.Teardown` to `ZmxRunner.endSessions`: the agent core's `teardown`
picks the idle shells (probe says `""`, no busy agent — a MISSING probe entry
is not idle), types their `exit` and stops Codex's background terminals; the
rest wait up to `teardownGracePeriod`, then whatever is still listed is `killAndWait`ed. **A FAILED
`zmx list` is "unknown", never "empty"**: `listZettySessions` answers `[]` on
failure, which would read as every session gone, skip the kill and release
live surfaces — so `endSessions` lists through its own nil-on-failure helper,
kills the whole plan when it never got an answer, and re-lists after the kill
to `--force` any survivor before calling back. **Every teardown zmx call is
bounded** (`ZmxRunner.teardownCallTimeout`, 5 s; a `send` that TIMED OUT
skips the rest — an ordinary failure, a shell already gone, must not cost the
others their `exit`): a hung zmx would otherwise hold the panes — and any queued wake —
forever. The timed `runData` reads on a worker and waits with the deadline,
because the read blocks until EVERY holder of the pipe exits and a child can
outlive a SIGKILL of its parent (measured: a TERM-ignoring shell held a plain
read for its child's full 30 s). ONE deadline covers the read AND the exit,
via a `terminationHandler` installed before launch: a process can close stdout
and keep running, so a bare `waitUntilExit` after the read was the same
unbounded wait. Untimed calls are unchanged.

**A queued wake keeps its intent** (`PendingWake`): it records the active
project at request time and, if the user has moved on when the teardown ends,
wakes IN PLACE (`wakeInPlace`) instead of yanking them back — and a background
verb's wake (`ensurePaneIsLive` → `revealProject(movesView: false)`) never
switches to it at all, since that path promises not to move the view.
`wakeProject` takes a `then:` continuation that runs once the project is
actually awake — the queued continuations are passed INTO the deferred wake,
so a project that must wait out a second teardown still runs them only once
awake;
`focusPane(at:)` and `focusPaneInTiles` continue there (re-locating by surface
id, since waking re-sorts projects) — acting after the call instead focused a
tab of whichever project was active. Until the
completion runs, the project's panes sit in `surfacesAwaitingTeardown`, which
`retainedSurfaceIDs` keeps — freeing a surface whose `zmx attach` client is
live is the main-thread block above. It used to fire `zmx kill` async and
prune in the same turn, i.e. race it. A wake during the window is queued in
`wakeAfterTeardown`: waking at once would reuse surfaces attached to dying
sessions. A shell exiting on its own does not close its pane — Zetty never
sets the surface's `onClose` — so the layout survives the `exit`.
The pure `BackgroundPanePolicy` and config parsing remain for a future safe
reintroduction; do not wire them back to `SurfaceRegistry.prune` without proving
that preserved `zmx attach` teardown cannot block the main thread.
