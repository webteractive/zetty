---
paths:
    - "Sources/ZettyCore/Session/**"
    - "Sources/ZettyCore/Recovery/**"
    - "App/Sources/App/ZmxRunner.swift"
    - "App/Sources/App/ScrollbackRestore.swift"
    - "App/Sources/App/RestartRecoveryRunner.swift"
    - "App/Sources/App/RecoveryCheckpointWriter.swift"
    - "App/Sources/App/RecoveryTally.swift"
    - "Sources/ZettyCore/Persistence/DurableFile.swift"
    - "App/Sources/App/AgentSessionLookup.swift"
    - "App/Sources/App/ZmxBinaries.swift"
    - "App/Sources/App/TerminalViewController+ZmxMigration.swift"
    - "scripts/zmx.pin"
    - "scripts/fetch-zmx.sh"
commands:
    - "zmx "
    - "zetty quit"
triggers:
    - "changing preserve-sessions or zmx session handling"
    - "restart recovery or resuming agents after a power-off"
    - "power-loss recovery or the rolling recovery checkpoint"
    - "a preserved pane reattaches wrong, loses scrollback, or launches a plain shell"
    - "changing scratch panes or how sessions are reaped"
    - "bumping or changing the bundled zmx"
---

# Session preservation, restart recovery and reattach

> Split out of `CLAUDE.md` / `AGENTS.md` (which stay under the agent context
> limit). This file is authoritative: edit it here, then run `hydra sync`.

- **`preserve-sessions = true|false`** (default true; an explicit `false`
  in an older config stays) — panes run inside
  [zmx](https://github.com/neurosnap/zmx) sessions (`zmx attach zetty-<uuid8>`, one per pane) so
  they survive app quit/relaunch; reattach replays terminal state. Quit
  survives, explicit close kills (via `registry.prune` → `zmx kill`); a
  one-shot startup reap kills `zetty-*` sessions no restored surface owns
  (crash leftovers), and Settings offers a manual kill too. The ORPHAN diff
  uses `WorkspaceModel.sessionOwnerSurfaceIDs` (ALL projects, hibernated
  included), because the same pass sweeps `<uuid>.cwd` files and a dormant
  pane needs its cwd to wake at. **A hibernated project owns no SESSIONS,
  though**: hibernation's kill is best-effort (zmx missing, a crash, or a tile
  respawning a pane), and `reconcileSessions` ends any survivor through the
  hibernation teardown (`endLeftoverSessionsOfHibernatedProjects`, see
  `surfaces-and-memory.md`). This reverses the earlier rule that spared them —
  the user's ruling: a hibernated project must have no session at all. zmx
  ships inside the app (see "The bundled zmx" below); a bundle whose helper is
  missing falls back to plain shells with a one-time alert saying to
  reinstall. Pure logic in
  `ZettyCore` (`SessionPersistence`); process IO in `ZmxRunner`.
  Reattach gotchas handled in the app layer:
  - **`ZMX_SESSION` is stripped** from the attach command (`env -u`) and from
    every zmx subprocess: inherited from a zmx-backed terminal (Supacode, or
    Zetty itself), `zmx attach` would *kill* that session instead of
    attaching the target.
  - **zmx's detach key is off** (`ZMX_NO_DETACH_KEY=1`) in every attach
    Zetty runs: the bare command, the restore script and the attach served
    to another Mac. zmx otherwise detaches on Ctrl+\ (0x1c, which a plain
    prompt gets), the pane's command ends over a live session, "Process
    exited" shows, and the next key closes the pane. zmx 0.6.0 doesn't read
    the variable, so its sessions keep the key until they end (found driving
    real keys, 2026-11-20). **The variable is the client's alone**: zmx
    starts a new session's shell with the attaching client's environment,
    so both attach commands hand zmx `~/.zetty/session-shell.sh` as
    `$SHELL` (`SessionPersistence.sessionShellContents`, written at launch
    by `ScrollbackRestore.sessionShell()`, with the account's login shell
    in `ZETTY_SESSION_SHELL`). It unsets the variable, puts the real
    `SHELL` back and execs the login shell as `-zsh`/`-bash`, as zmx would.
    Before, the shell inherited it and a `zmx attach` run inside a pane
    had no detach key, in every shell (security review of
    9e58763..cb4df1b). The daemon's command line is unchanged
    (`ZmxDaemons` still finds it); an attach to an existing session starts
    no shell. If the wrapper can't be written, new sessions start their
    shell as zmx does.
  - **Repaint nudge** — zmx replays screen contents but a running TUI paints
    only deltas, so a reattached pane stays half-drawn; 1.5s after a pane's
    surface appears the window is shrunk 1pt and restored
    (`nudgeAfterReattach`). It reaches only panes on screen, and 1pt is often
    less than a row.
  - **A pane starts at its real size.** A new terminal view has no frame
    (`SurfaceRegistry.newTerminalFrame`), so libghostty builds its surface,
    and starts the attach, at the first real size layout gives it, and
    `rebuildSurfaceNodeView` lays out at once. A 720x480 placeholder started
    every pane at 65x19 first: zmx logged `init resize rows=19 cols=65`, then
    the real size within the same second, and Claude Code, drawn at 65
    columns, never redrew at the real width (hydra on the mini, 2026-11-17).
    A SIGWINCH alone didn't fix it: Claude saw no change in its size.
  - **Scrollback restore** — `restore-scrollback` (default true): panes launch
    through a generated wrapper (`~/.zetty/scrollback-restore.sh`, contents in
    `SessionPersistence.restoreScriptContents`, written idempotently by
    `ScrollbackRestore.ensureScript()`) that replays `zmx history <session>
    --vt` into the surface before attaching — full scrollback with
    attributes survives quit/relaunch. The wrapper stays as the attach's
    parent (it no longer `exec`s): an attach ended by
    `SessionPersistence.repaintSignal` (SIGUSR1) is restarted after a fresh
    replay, fetched before the screen is cleared so the pane never sits
    blank (`aRepaintFetchesTheScreenBeforeClearingIt`), which is how a pane another Mac drew is repainted
    (`remote-machines.md` → Taking the size back). Any other exit ends the
    wrapper with the attach's status. Only signal the wrapper's own attach
    (`ZmxAttachProcesses.repaintablePIDs`): the session's daemon can match
    `zmx attach <session>` while its first attach lives, and SIGUSR1 ends it. Plain-token invocation (`/bin/sh
    <script> <zmx> <session>`) because ghostty's `command` parser can't be
    relied on for quote grouping; the script's `unset ZMX_SESSION` covers the
    strip for both zmx calls. Script write failure falls back to the bare
    attach (session preserved, replay lost).
  - **A recovery snapshot is replayed INSIDE the new session**, not before
    it. The attach creates a brand-new session (the old one died), and its
    first draw clears the screen (`ESC[0m ESC[2J ESC[H`), so a snapshot the
    wrapper printed came back blank on every restart recovery, for shell panes
    especially (Claude hid it by reprinting its conversation on `--resume`).
    With the session shell in play (`ZETTY_SESSION_SHELL` set) the wrapper
    prints the file once, for scrollback, and exports
    `ZETTY_RESTORE_SNAPSHOT`; `session-shell.sh` cats it, deletes it, prints
    `restoreDivider` and unsets the variable before the real shell starts, so
    the replay also lands in the session's own history and `zetty capture`.
    Without the session shell the wrapper keeps the old print/delete/divider.
    An attach to a session that already exists runs no session shell, and the
    file is left for the sweep (2026-12-04).
  - **Scratch panes ARE preserved, and that is a deadlock fix, not a feature.**
    Without a session a scratch pane's pty child is the shell with its agent
    under it; closing such a pane while that agent is still writing wedges the
    main thread FOREVER — `Subprocess.stop` stops draining the pty while waiting
    for a child that is blocked writing to it, and `Surface.deinit` joins that
    thread from main. `SIGKILL` cannot clear it (the child is unreapable until
    the pty dies) and recovery is `kill -9` on Zetty. It fired on consecutive
    mornings from a scratch pane running Claude. With a session the pty child is
    a `zmx attach` LEAF, which dies cleanly — UNLESS it is mid-write when the
    surface stops draining: that froze the app 2026-10-06 on a preserved
    pane. Closing now ends the session before freeing; see
    `surfaces-and-memory.md` → "Closing a pane". Scratch follows the GLOBAL
    `preserve-sessions` only — it is rooted at home and would otherwise adopt
    the settings of whatever project shares that path — and
    `AppDelegate.killScratchSessions()` ends those sessions in
    `applicationWillTerminate` (the one choke point every quit path reaches), so
    none outlives its pane. That last part is load-bearing: scratch hosts
    account sign-ins, and a surviving session would carry that account's
    environment. Spec: `docs/superpowers/specs/2026-09-18-scratch-pane-deadlock-design.md`.
    On zettyd a scratch pane is `Owner::Client` of the app's claim and ends
    once the app is gone, the same guarantee; `zetty-rs scratch` makes the
    server's own (`zetty-server.md` → "Scratch panes").
  - **Title persistence** — zmx never replays the title escape sequence, so
    each surface's last emitted title persists as `Surface.lastTitle` in
    `workspace.json` and seeds the tab name until the program emits a fresh
    one (`SurfaceRegistry.title` returns nil for the empty initial title so
    the fallback engages).

  - **Restart recovery** (`zetty-restart-recovery`, default true; the
    original spec was never committed, the power-loss half is
    `docs/superpowers/specs/2026-12-02-power-loss-recovery-design.md`). A
    restart/shutdown/logout kills zmx too, so `applicationShouldTerminate`
    classifies the quit from the Apple Event's `kAEQuitReason` (pure
    `QuitReason`; ⌘Q/`zetty quit`/`NSApp.terminate` carry no reason → ordinary)
    AND its sender: only `loginwindow`'s quit is a power-off. System
    Settings' "Quit & Reopen" after a privacy permission change sends a quit
    with a restart reason too; on 2026-11-13 it ran restart recovery on both
    Macs (the log now says "quit: event from <sender>"),
    returns `.terminateLater`, captures `zmx history --vt` per preserved pane
    within `RestartRecovery.shutdownBudget` (5s, durable per-file writes — a late
    finisher leaves a whole unreferenced file the next launch sweeps, never a
    partial one), writes `~/.zetty/restart-recovery.json`, and ALWAYS replies
    true — never cancel a shutdown. **The manifest is the only signal that
    sessions died from a power-off**; the next launch deletes it the moment it
    reads it, so a crash mid-recovery can't loop, and its absence (crash, panic,
    plain quit) is the ordinary path. Snapshots replay through the wrapper
    script's third argument (`attachCommand(…, snapshotPath:)` — passed only for
    manifest surfaces, so an ordinary launch renders byte-identical commands);
    resumes (`RestartRecovery.resumeCommand`:
    `cd '<agent cwd>' && claude --resume '<id>'` / `codex resume '<id>'`, ids
    validated `[A-Za-z0-9._-]{1,128}` at hook-parse time, cwd single-quoted via
    `ShellQuote`) go through `pendingStartupCommands` — the
    never-re-run-into-preserved-sessions rule holds because the manifest exists
    only when those sessions are dead. The session id comes from hook payloads
    (Claude `session_id`, Codex `thread-id`) into `AgentState.session`; Claude
    also gets a `SessionStart → idle` hook so `/clear` and `--resume` refresh
    the id (`idle`, never `running` — a just-started agent is waiting). Launch
    at login is `SMAppService.mainApp` with NO config key (system-owned state,
    same reasoning as `zetty-home-path` being a single source) — and it
    registers whichever bundle called it, so toggle from `/Applications`.
    `zetty quit --simulate-restart` is the test path, reusing
    `performPowerOffRecovery(killingSessions: true)`. Sending the app the
    quit Apple Event yourself (`kAEQuitApplication` + `kAEQuitReason` =
    `kAERestart`) no longer exercises the real path: since 85cc88c a quit is a
    power-off only when loginwindow sent it, and that event's sender is
    osascript or the test tool, so it reads as an ordinary quit. The real path
    needs a real restart.
  - **Session ids come from TWO sources, and the probe outranks the detector.**
    Hooks name the pane exactly but only fire when the agent acts, so a
    long-running Claude or a Codex pane that never finished a turn would resume
    nothing — on the reference workspace hooks alone covered 2 of 11 panes.
    `AgentSessionLookup` (App) therefore reads each harness's OWN store for any
    agent pane the probe sees without a session: Claude's
    `~/.claude/projects/<slug>/<id>.jsonl` (file name IS the id; slug = every
    non-alphanumeric character → `-`, undocumented so a candidate is CONFIRMED
    against the `cwd` recorded inside before use) and Codex's
    `~/.codex/sessions/<date>/rollout-*.jsonl` (first line carries `id` + `cwd`;
    `codex resume --last` is NOT used — it is global, not per-directory, so it
    would resume one pane's conversation into another). Policy is pure in
    `AgentSessionStore`: newest-first, one per pane, never a duplicate, never an
    id a hook already claimed. **The agent KIND for a looked-up session must
    come from the probe, not `AgentState.kind`** — a pane can carry a stale kind
    from the era when hook events matched by directory, which produced
    `codex resume <claude id>` for two panes; the `resume tally` log line records
    probe/detector/chosen so it can't regress unseen.
  - **A captured snapshot must be SANITIZED before it is replayed**
    (`SnapshotSanitizer`, pure + tested). `zmx history --vt` reproduces what the
    pane emitted, and an agent killed by the power-off never undid its terminal
    modes — every real snapshot carried `?1049h` (alt screen) plus
    `?1000h`/`?1002h`/`?1003h`/`?1006h` (mouse) and `?2004h`, with no resets.
    Replayed verbatim into a fresh shell that leaves the pane hostile: the shell
    runs inside the alternate screen (so the replay is invisible in scrollback
    AND no divider appears) and mouse reporting stays on with no TUI to consume
    it, so every pointer movement types an escape at the prompt — observed as a
    pane full of `zsh: command not found: 39`, whose interleaved bytes also
    mangled the resume being typed into it, so that pane's agent never came
    back. The sanitizer strips every DEC private mode set/reset and any scroll
    region, keeps text/SGR/cursor motion, and appends a reset trailer
    (margins, attributes, cursor, mouse off).
    Two cursor traps, both of which blanked the replay (2026-12-04): **the
    margin reset `ESC[r` homes the cursor**, so the divider landed on row 1
    and the shell's first prompt (`ESC[J`) wiped everything below; the
    trailer wraps it in `ESC7`…`ESC8` and ends with CRLF so the divider gets a
    row of its own. And **`zmx history --vt` ends with one absolute cursor
    position for the old screen**, counted from that screen's top; replayed
    below the scrollback it points rows too high, over the replay. The
    sanitizer drops the LAST `CSI…H`/`…f` when nothing visible follows it
    (only escapes and whitespace); one that text follows is kept. A
    full-screen program's screen still replays as plain lines, not its old
    layout.
  - **Power-loss recovery: the rolling checkpoint** (spec
    `docs/superpowers/specs/2026-12-02-power-loss-recovery-design.md`). A
    power cut, panic or forced logout never sends the quit, so no manifest
    exists. While Zetty runs, `RecoveryCheckpointWriter` (App) keeps
    `~/.zetty/recovery-checkpoint.json` current: the same
    `RestartRecovery.Manifest` (built by `RecoveryTally`, shared with
    `performPowerOffRecovery`) plus `bootSession` (`kern.bootsessionuuid`,
    `BootSession`). Records every 60 s and, debounced 2 s, on a new hook
    session or a layout change; captures with the first pass (60 s in) and
    then every 300 s, serially at utility
    QoS, to `~/.zetty/snapshots/<session>.ckpt.vt`, rewritten only when the
    sanitized bytes changed (`SnapshotDeduper`). Candidates are awake,
    non-scratch panes (captures only where the project preserves sessions);
    an entry with neither a session nor a snapshot is skipped, so a pane in a
    project not yet visited this run (no session yet) is not in it. A pane
    whose project does not preserve sessions is marked `unpreserved`: it has
    no zmx session, so `decide` leaves it out of the "sessions died" test
    (counting it read every ordinary ⌘Q as sessions dying and resumed its
    agent on each relaunch); it still recovers after a reboot. No timed pass
    runs until the first 60 s tick (plus 2 s per queued resume): a pass at
    launch would replace the last run's checkpoint before the probe and hooks
    see any agent. That first pass captures; until 2026-12-04 the first
    capture waited for the 300 s tick, so for five minutes after every launch
    a power cut brought agents back with no screens. **Session lookups that
    find nothing back off** (`LookupBackoff`: 60 s, doubling, at most 15 min,
    timed from the pass's start so a one-interval wait lands on the next
    pass); a new agent, directory or login for the pane is looked up at
    once. Each Codex lookup can read up to 250 rollouts, and a pane can miss
    for good. While it runs, every file
    mutation is on one serial queue, so `discard()` beats a pass already
    under way; main only waits on that queue briefly, because `stop()`
    advances a `CheckpointGeneration` that a pass checks before each capture
    and before writing, and each capture is bounded by
    `RecoveryCheckpoint.captureTimeout` (5 s). Without both, one hung
    `zmx history` stalled every later pass and froze ⌘Q, Shut Down and the
    Settings switch behind it (final review, 2026-12-04).
  - **Deciding at launch** (`RecoveryCheckpoint.decide`, pure;
    `applyLaunchRecovery`). A clean-restart manifest wins and deletes the
    checkpoint. Otherwise the checkpoint is applied through
    `applyRecoveryManifest`, then rewritten under this boot (below), when its
    `bootSession` differs from
    the current one (`uncleanReboot`), or on the same boot when NONE of the
    sessions it names exist and `ZmxBinaries.launchScan` was complete
    (`sessionsDied`; one live session or an incomplete scan is an ordinary
    launch). The scan's verdict is `ZmxDaemons.launchScan` (pure, tested
    end to end into `decide`): nil when `ps` failed, the helper did not run,
    or the socket folder could not be listed (a missing folder is an empty,
    complete scan). **Staleness**: a checkpoint `workspace.json` outran by more than
    `stalenessMargin` (300 s) is ignored and deleted (`stale`); age alone is
    not the test, since ⌘Q, days away, then a reboot must still recover. A
    torn or missing file reads as no checkpoint. Log lines: `recovery:
    clean-restart manifest`, `unclean reboot (checkpoint written …)`,
    `sessions died without a reboot (…)`, `checkpoint ignored, workspace
    changed Ns after it`, `ordinary launch[, N waiting screen(s) kept]`.
    **An ordinary launch carries the checkpoint over**
    (`RecoveryCheckpoint.carriedOver`): the writer gets it as
    `.previous`, keeps the snapshot paths whose files still exist, and writes
    it back `restamped` at once, so a `workspace.json` save in the first
    minute no longer makes it read as stale, and the last run's screens stay
    in it until the first capture. Screens a recovery left for panes that
    never came up (a project not opened before the next ⌘Q) are replayed
    too: `RecoveryCheckpoint.pendingReplays` picks the recovery-named
    `<session>.vt` of preserved panes with no live session (none when the
    scan was incomplete) into `recoverySnapshotPaths`. Before 2026-12-04 that
    relaunch dropped them. **Orphaned temp files** from a durable write cut
    off by the power (`.<target>.<UUID>.tmp`) are removed at launch in
    `~/.zetty`, its snapshots folder and the app-support folder, when over
    60 s old (`DurableFile.removeOrphanedTemps`). After a checkpoint recovery with
    Launch at login off, a one-time prompt offers **Turn On** / **Not Now**
    (`ZettyLoginItemOfferDeclined` remembers Not Now). It is a window of its
    own (`FloatingPrompt`), never a sheet: AppKit refuses
    `NSApp.terminate` while a sheet is up, so the first build's sheet made
    `zetty quit`, SIGTERM and a restart do nothing until someone answered it
    — and this offer appears at launch with nobody at the Mac. Quitting with
    it open records no answer. If Turn On fails, a second `FloatingPrompt`
    says so with the error and an **Open Login Items** button (it used to
    be logged only); the Settings switch shows its own inline error.
  - **After any recovery the applied manifest goes back on disk.**
    `applyRecoveryManifest` first renames each `.ckpt.vt` it will replay to
    `<session>.vt` (`RestartRecoveryRunner.prepareForReplay`), so the
    writer's captures can neither replace nor delete a replay still waiting
    for its pane, and a later hibernate/wake finds the file gone and replays
    `zmx history` as usual. The writer then gets that manifest
    (`start(initialDelay:inherited: .recovered(…))`), keeps its snapshot paths, and writes
    it back `restamped` under the current boot once the delay ends (2 s per
    resume, at least `recoveredWriteBackDelay`, 5 s). Before that,
    `applyLaunchRecovery` has already written the same manifest `restamped`
    the moment it was applied, never deleting it: a launch that hangs or
    crashes before any pane comes up leaves it for the next launch, which
    finds none of its sessions alive (`sessionsDied`) and recovers again,
    while one live session makes that launch ordinary, so no resume is typed
    into a running agent. Deleting it on apply left nothing to recover after
    a second power cut in the first ~minute — brownouts do that (final
    review, 2026-12-04) — and after the force quit of a launch that hung at
    boot (2026-12-05, the TerminalRuntime deadlock). A
    pane with no capture yet keeps its old path, so an unvisited project's
    pending replay survives another outage too, and an ordinary relaunch
    (above).
  - **Which quits keep or drop it.** An ordinary quit writes one last
    records-only pass synchronously (`writeFinalRecords`, cached lookups, no
    capture): after ⌘Q the sessions live on and a reboot before the next
    launch must still find their agents. A quit that ends sessions on purpose
    (Shut Down Zetty, `--kill-sessions`) calls `discard()`, deleting the
    checkpoint and its captures, so a reboot can't bring that work back.
    Turning `zetty-restart-recovery` off deletes it too.
  - **Durable writes** (`DurableFile`, ZettyCore): temp file in the same
    directory, created 0600, `F_FULLFSYNC` (fsync where refused), rename.
    `Data.write(.atomic)` never flushes, so after a power cut a file can come
    back empty or old. The checkpoint, its captures, the restart manifest's
    snapshots and `workspace.json` all go through it. Snapshots are
    owner-only because scrollback can hold anything a pane printed. A write
    cut off before its rename leaves its temp file, swept at the next launch
    (above).
  - **Test path**: `zetty quit --simulate-power-loss` writes the final
    records, kills every zmx session and quits with no manifest; the next
    launch takes `sessionsDied`. The boot-change trigger is covered only by
    the pure tests and a real power pull. The first capture comes 60 s after
    the writer starts (`checkpoint: captured N pane(s)`), so wait a minute
    before simulating if the replay is what you are checking. **Symlinked
    project paths**: a project opened as `/tmp/w` has its pane cwd as
    `/tmp/w`, but Claude records getcwd(3)'s `/private/tmp/w` and files
    transcripts under that slug, and Codex records it in each rollout, so
    `AgentSessionLookup` looks under both (`recordedCwdCandidates`,
    `PhysicalPath` = `realpath`, since `URL.resolvingSymlinksInPath` strips
    `/private`). Before 2026-12-04 such a pane got no session from the
    lookup. Checked end to end in the test copy: Claude in `/tmp/zti/wc`
    was found (`session store: 1 of 1`) after two backed-off misses.
    **Transcript heads are read capped** (64 KB of a Claude transcript for
    its `cwd`, 256 KB of a Codex rollout for its first line) and decoded
    leniently (`AgentSessionStore.lines(inSlice:limit:)`): strict UTF-8
    decoding rejected a whole slice whose cap cut a multi-byte character,
    so a transcript longer than the cap with non-ASCII text near it was
    never matched (found in the 2026-12-05 review).
  - **Recovery panes are spawned eagerly but STAGGERED**
    (`spawnPanesAwaitingResume`, `resumeSpawnInterval` 2s). A pane has no pty
    until its tab is shown and the resume rides on that spawn, so a project's
    non-active tabs would wait for a click; the fix reuses the CLI's transient
    `ensurePaneIsLive` select-spawn-restore so the view never moves. Spacing is
    load-bearing, not politeness: each pane costs a GPU surface and starts an
    agent process, and 11 agents launching together took the reference machine
    past load 35. Hibernated projects are skipped — they were dormant before
    the power-off and waking them would spawn work the user put away. A
    hibernated pane's own way back is separate: its handoff, queued by
    `queueHandoffWakes` when the project is woken (see
    `hibernation-handoffs.md`). When both name one pane at launch, the
    recovery resume wins.
  - **A resume comes back under the login its agent was RUNNING as.** A
    recovered pane respawns a shell carrying the account it was SPAWNED with,
    so an agent started by `zetty run <account>` would otherwise resume under
    the wrong login, and the session lookup would scan the wrong config dir.
    The tally records `Entry.agentAccount` (the harness's account, read on main
    via `harnessAccount` before the off-main tally; the lookup gets
    `Target.configDirectory`). At relaunch `RestartRecovery.pinnedLogin`
    prefixes that login's `CLAUDE_CONFIG_DIR` / `CODEX_HOME` onto the resume
    when it differs from the spawn account — or, for the DEFAULT login in a
    pane spawned on an account, removes it with `env -u` (the tally records
    `@default` too, for exactly this) — which is why `agentAccounts` loads
    BEFORE the manifest is applied. `holdRunningAccountForResume` re-sets
    `runningAccountID` and HOLDS it: the resume waits `resumeGracePeriod` in a
    bare shell, and the foreground probe would otherwise read that shell as
    the `zetty run` having ended and clear the override the resume is about to
    bring back. The hold lasts until the probe sees the agent, or 30s past
    delivery.
  - **A resume is never typed into a pane whose agent is still running.** The
    manifest assumes the power-off killed everything, and a restart CANCELLED
    after Zetty quit breaks that: the app relaunches, sessions are alive, and
    the resume lands in a live agent's prompt (observed for real). Resumes are
    queued guarded (`queueStartupCommands(_:asAgentResume:)`), wait
    `resumeGracePeriod` (4s, past the foreground probe's first poll), and are
    dropped when the probe reports an agent in that pane. Template and clone
    startup commands stay unguarded — they only ever target new panes. Every
    such line clears the shell's line first (`ShellLine.typed`,
    `hibernation-handoffs.md`), so keys typed into a new pane are never run
    glued to it.

## The bundled zmx

zmx ships inside the app since 2026-11-13 (spec:
`docs/superpowers/specs/2026-11-13-bundled-zmx-design.md`). Homebrew, `zmx.sh`
downloads and `~/.zetty/bin/zmx` are no longer used for new sessions.

- **The pin.** `scripts/zmx.pin` names the version and the sha256 of both
  architectures' upstream release tarballs. `scripts/fetch-zmx.sh` (pre-build
  phase) downloads them into `Derived/zmx/<version>/`, refuses a checksum
  mismatch, and lipos `Derived/zmx/zmx`; the "Bundle zmx" phase copies it to
  `Contents/Helpers/zmx` and signs it (identifier `co.webteractive.zetty.zmx`,
  hardened runtime). `package.sh` re-signs it with the Developer ID before the
  app, and refuses a helper that doesn't report the pinned version or isn't
  universal.
- **Versions don't mix (measured 2026-11-13, throwaway `ZMX_DIR`).** zmx 1.0
  made daemons and clients version-locked. A cross-version `list` is harmless:
  the other version's sessions show `err=Unexpected` (1.0 client) or
  `err=Timeout` after about 1 s each (old client probing a 1.0 daemon), and
  sockets and daemons survive. But **a 1.0.1 `kill` or `history` aimed at a
  0.6.0/0.8.1 daemon hangs** until killed, and 1.0's `list --short` leaves
  other versions' sessions out entirely (the full `list` names them).
- **So every session is driven by its own binary** (`ZmxBinaries`, prepared
  once at launch before anything lists or attaches):
  - The bundled helper is copied to `~/.zetty/zmx/<version>/zmx` and new
    sessions run that copy, a path that outlives app updates.
  - Each live `zetty-*` daemon is found in the process table (`ZmxDaemons`:
    launchd parent, `zmx attach <name>`; with two such rows, the one with the
    shell under it), its real executable read with `proc_pidpath`, its version
    with `zmx version`, and that binary copied into the store too. A
    `brew upgrade` would otherwise swap 0.8.1 for 1.0 at the same path and
    strand its sessions.
  - `ZmxRunner` routes every call naming sessions to that session's binary
    (`ZmxCommand.targetSessions`); a `kill` across versions runs once per
    binary. Listing uses the bundled binary's full `list`, and an unreachable
    session's pid comes from its daemon's child in the process table.
  - **Only this user's daemons, and only safely owned binaries.** Session
    names show in `ps` to every account, so before running or copying a
    daemon's binary Zetty checks the daemon's uid (`proc_pidinfo`) is this
    user's and the file is owned by this user or root and not group- or
    world-writable (`ZmxBinaries.trustedExecutable`; security review,
    2026-11-13). Anything else is treated as unreachable.
  - **A session whose binary is gone** (vanished before any launch could copy
    it) is unreachable: nothing sends it a zmx command, and its pane runs a
    notice with the daemon's pid instead of `zmx attach`, which would start a
    fresh session over the name or hang against it.
  - **Except a store copy a later launch replaced (2026-11-14).** Each build
    signs its zmx helper anew, so `install` finds the bytes changed and
    replaces `~/.zetty/zmx/<version>/zmx`; a daemon started from the old copy
    then runs a deleted file and every such tab came back "cannot reattach"
    after installing b0ed43e. `proc_pidpath` fails for a deleted executable;
    `proc_regionfilename(pid, 0)` still names it (by the copy's temporary
    `.zmx-<uuid>` name, as `lsof` shows). `ZmxBinaries.replacedStoreCopy`
    routes a daemon of this user whose deleted executable sat directly in a
    store version folder (`ZmxVersion.storeVersion`, the store compared by
    `realpath`, since `URL.resolvingSymlinksInPath` strips `/private`) to that
    folder's current copy, under the same ownership checks: copies of one
    version speak one protocol.
  - Version directories no live daemon uses are pruned at launch, and only
    after a complete scan (helper `version`, socket folder and `ps` all read):
    a failed scan finds no daemons and would delete the copies old sessions
    run from.
  - Only sessions whose socket is in this app's folder are mapped (the
    `socket_dir` from `zmx version`): the process table also holds other
    Zetty instances' daemons.
  - `listZettySessions` leaves unreachable sessions out, since all its
    callers mean to end them and no zmx can; a hibernate teardown lists with
    the full `list` too, so another version's session is never read as
    already gone (final review, 2026-11-13).
  - The wrapper scripts check a session with `zmx history`, whose exit
    status says whether it is there, and ask `"$1" list` only when history
    fails. Run with an old session's binary, `list` waits about 1 s per
    session of another version while old and new sessions coexist: 4s on the
    mini, which left a pane blank for that long on each repaint and lost a
    viewing Mac's claim (2026-11-17).
  `NSHomeDirectory()` honors `CFFIXED_USER_HOME`, so the isolated test app
  keeps its copies under its own home.
- **`zetty zmx <args>`** execs the right zmx from a shell without the app
  (`ZmxBinaries.resolveForCLI`): the bundled copy, or the binary of the named
  session's daemon. It refuses zmx's trailing-`*` patterns, which zmx would
  expand across every version's sessions. Agents and the repo's own checks count real sessions with
  `zetty zmx list`, never a bare `zmx` (a Homebrew 0.8 `zmx list` cannot see
  1.0 sessions).
- **Moving panes onto the bundled zmx (2026-12-09; spec
  `docs/superpowers/specs/2026-12-09-zmx-auto-migration-design.md`).** A
  session started on an older zmx used to stay on it for good. Now:
  - **The map lasts only as long as the daemon.** `ZmxBinaries` keeps a
    `ZmxSessionLedger` (binary, version, daemon pid per mapped session).
    `binary(for:)` drops a session whose pid is gone (ESRCH) or whose socket
    left `socket_dir` and hands the name the bundled copy, so a pane
    re-created on it in the same run never starts on the old binary.
    `version(for:)` / `isOnBundledVersion(_:)` / `staleSessions` read it.
  - **Retiring a version.** When a version's last session ends (the
    ledger's `drop` / `dropEnded` say so), `~/.zetty/zmx/<version>/` is
    deleted in the same run: `ZmxRunner.kill` and `endSessions` call
    `sweepAfterEnding` (waits up to ~3 s for the daemons to go), and the
    migrator's 60 s timer sweeps. Never the bundled version's folder; the
    launch-time prune stays the backstop.
  - **The move** (`TerminalViewController+ZmxMigration.swift`) is
    `respawnPane`'s shape: a new `Surface` (new id, so a new session name on
    the bundled zmx) in the same slot via `swapPaneSurface`, carrying cwd,
    account, running account, file tree, `lastTitle` and focus. Before it,
    `zmx history --vt` is read with the OLD binary (routed; another
    version's would hang), sanitized like a restart snapshot and written to
    `RestartRecoveryRunner.snapshotPath(for: newID)`; the session command
    provider passes it with `snapshotKind: .moved` (the wrapper's `$4`).
    **It is replayed exactly like a restart snapshot**: printed once by the
    wrapper for scrollback, then handed to the new session's shell
    (`ZETTY_RESTORE_SNAPSHOT`), which replays it after zmx 1.0.2's
    create-time clear (`ESC[2J ESC[H`) so it is in the session's own
    history. `$4` travels on as `ZETTY_RESTORE_KIND` and only picks the
    divider: `── moved to the bundled zmx ──` instead of the restart one.
    (The migration was built in a worktree cut before the power-loss work
    and added its own `ZETTY_REPLAY_FILE` hand-off for the same clear; it
    was folded into the existing one when merged, 2026-12-09.) An agent's
    resume line is
    queued (`queueStartupCommands(asAgentResume:)`) under a boot cover. The
    old session ends through `onSurfacesClosed` (the routed kill). Log line:
    `zmx: moved <old> (<old version>) to <new> (<bundled version>)`.
  - **When.** Only while `staleSessions` is non-empty: a first pass ~20 s
    after launch, a pass when the foreground probe changes or an agent
    reports (coalesced), and a 60 s fallback timer that stops once none is
    left. One move at a time, 3 s apart; a failed move is logged, leaves the
    pane as it was, and backs off 5 min (automatic pass only).
  - **The rule is `ZmxMigrationPolicy.decide`** (pure, tested). Never moved:
    unreachable, scratch, hibernated or hibernating, another job in flight
    on the pane (restart, handoff, pending start), or watched from another
    Mac (`RemoteServer.isServing`). Automatic only: not the focused pane
    within 30 s of a key, not backing off. Then: idle shell (probe `""`)
    moves unless it has jobs on its terminal (`npm run dev &`, an editor
    stopped with ^Z: `ForegroundProcess.shellHasJobs`), which ending the
    session would hang up; a pane whose foreground cannot be read is
    unprobed, never an idle shell. Claude only when
    `BusyPaneGate.handsOffQuietly`, with a conversation to resume
    (else it waits), AND its prompt box reads empty (the core's `boxEmpty`,
    `prompt_box::box_is_empty`; a box it could not read answers `unread` and
    the pane waits): `needsAttention` is both "a minute at its prompt" and a
    permission question, and only the box tells them apart (a question puts
    a menu there), so a draft or a question waits (2026-12-20 bug sweep).
    Codex and anything else are busy. The foreground is the migrator's own
    `probePanes` reading (the 3 s probe pauses while no window is visible),
    and the verdict is re-taken on main after the screen is read; a changed
    verdict leaves the pane, and so does a restart, handoff or other job
    started on it meanwhile (checked again just before the swap).
  - **`zetty zmx migrate <pane>|--all [--force]`** decides now and answers
    before the panes move; `--force` overrides "busy" only (a remote viewer,
    a missing conversation and the rest still refuse). Refused over
    `remote run`. `zetty status` shows `‹zmx X›` on a pane still on an older
    version (`StatusSnapshot.Pane.zmx`, absent when bundled).
  - **`zetty-zmx-auto-migrate = false`** stops the automatic pass; the verb
    still works.
  - **The pipeline has a second target, `.server`** (`zetty migrate`,
    `ZmxMigrationPolicy.Target`): the same rules without the version test,
    and a replacement that is a server pane, not reported through
    `onPaneReplaced`. See `zetty-server.md`, "Server panes". The first
    pass's settle (20 s after launch) now runs whether or not an older zmx
    was found, so moves queued on a Mac with none still start.
  - The isolated test app gets no hook events, so its Claude is never
    "idle" and only `--force` moves one there.
- **macOS privacy grants (Accessibility, Screen Recording) reach a pane's
  programs only while the Zetty that started its session runs** (measured
  2026-12-10 with `responsibility_get_pid_responsible_for_pid`). TCC asks
  the "responsible process", which is inherited at fork from the Zetty
  process that spawned the session: client, daemon, shell and everything
  they start answer that Zetty's pid. When that Zetty quits (every install
  and relaunch), every process in the session, and every program started in
  it later, is responsible for itself, and a relaunched Zetty reattaching
  the session does not get it back. So a program run from such a pane
  (agent-desktop, say) is judged on its OWN grant, not Zetty's and not
  zmx's: moving panes onto the signed zmx does not make one zmx grant cover
  them. Only a daemon started with responsibility disclaimed (a
  `posix_spawn` with `responsibility_spawnattrs_setdisclaim`, which zmx's
  fork-based daemonize cannot do) would own its session for its whole life.
  A copy of Zetty launched from a shell is not responsible for anything it
  starts; test this with a copy started as its own launchd job
  (`launchctl submit`), or the result is meaningless.
- **Bumping the bundled zmx:** read upstream's CHANGELOG for protocol breaks;
  put the new version and both `.sha256` values in `scripts/zmx.pin`
  (re-check them against the downloads); build; in the isolated test app,
  start a session with the previous pin's binary and confirm the new build
  still attaches it, reads its history and kills it; update
  `THIRD_PARTY_NOTICES.md` if the license or what zmx compiles in changed.
  `scripts/check-libghostty.sh` reports a newer zmx release.

## Terminal signals through zmx

Checked 2026-11-16 in the isolated test app (zmx 1.0.1, libghostty-spm
2.2.2026110702), in a preserved pane, through `TerminalDelegateProxy`:

- **Pass through while attached:** OSC 9;4 progress (set and clear), OSC 777
  and OSC 9 desktop notifications, BEL, and OSC 133;D (one
  `commandFinished` per shell command, zsh integration). Each reached
  `SurfaceRegistry.onTerminalSignal`.
- **Anything sent while no client is attached is lost**: zmx replays the
  screen, not the escape sequences, the same reason it replays no title.
  Hooks and the mod cover detached panes (`agent-detection.md`).
- **Nobody answers `OSC 7501 ; ?`**: a raw read for 2 s after the query got
  nothing back, from zmx or from the pinned Ghostty. Claude Code therefore
  still sends its title glyph and OSC 9;4 in preserved panes. If either ever
  starts answering, Claude stops sending both, and Zetty must act on the 7501
  reports first (spec 2026-11-14, section 7.5).
