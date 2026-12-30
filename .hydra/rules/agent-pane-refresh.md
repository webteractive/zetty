---
paths:
    - "App/Sources/App/Tiles/ReloadingOverlay.swift"
    - "App/Sources/App/Tiles/RefreshSpinner.swift"
    - "App/Sources/App/Tiles/AgentRestartPresenting.swift"
    - "Sources/ZettyCore/Recovery/AgentResume.swift"
    - "App/Sources/App/TerminalViewController+AgentJobs.swift"
    - "Server/crates/zetty-agent-core/src/restart.rs"
    - "Server/crates/zetty-agent-core/src/relaunch.rs"
triggers:
    - "changing the pane refresh button or restarting an agent in place"
---

# Refreshing an agent pane

> Split out of `CLAUDE.md` / `AGENTS.md` (which stay under the agent context
> limit). This file is authoritative: edit it here, then run `hydra sync`.

`⟳` in a pane's gutter restarts Claude or Codex on its existing conversation.
`zetty restart-agent` and the Claude mod's `/z-reload` reach the same
request; only the button asks before interrupting a turn.

- **The restart is the agent core's** (`zetty-agent-core`, `restart.rs` and
  `relaunch.rs`; 2026-12-29): run in the app's copy of the core for a zmx
  pane (`CoreRequest.restart`) and in zettyd for a Server Project's server
  pane (`restart_agent`), so `zetty-rs restart-agent` works with the app
  quit. A
  server pane zettyd's workspace does not hold (Server Panes on in a
  project not switched to a Server Project, such as Home) is the app
  core's, like a zmx pane: zettyd answers "no pane" for it
  (`ServerProjectScope.zettydHolds`; 2026-12-30, ⟳ on such a Home pane
  failed with "no pane …" from 0.1.76 to 0.1.84).
  The app asks off main (`+AgentJobs`: `agentJobRoute`, `requestRestart`)
  and shows: the job's `jobStarted` covers the pane and spins ⟳, its
  `jobFinished` uncovers it, flashes ⟳ green on `back` or red otherwise,
  and shows the core's message (did not quit, not back yet, no session,
  kept input) in the sheet. The app covers a pane BEFORE a request it sends
  itself (so the cover is drawn before anything reaches the pty) and
  uncovers it again on a refusal; a restart zettyd runs for someone else is
  covered on its push. Before, this section's loop was Swift
  (`AgentRestartJob`, `AgentRelaunch`), with the gotchas below.
- **A cover never outlives the job's budgets.** The app's state now hangs
  on a finish it is told about, and a finish can be lost (zettyd restarted
  mid-job, `ServerAgentFeed` between subscriptions), so a cover still up
  150 s after it went up (the core's 30 s quit and 60 s return budgets,
  with room to spare) is lifted with a red flash and a `restart: no finish
  heard` log line.
- **The relaunch is shared with the handoff** (`relaunch.rs`, see
  `agent-handoff.md`): the same cover, quit and wait, with the line, the
  harness that comes back and the marker its input is looked for below as
  parameters. A handoff can bring back a different harness, so phase one
  waits on the OLD one going and phase two on the NEW one appearing.
- **How each harness is ended is `AgentResume.quit`, and it is NOT the same
  for both** (measured 2026-12-10 in the isolated test app). Claude gets
  SIGTERM to its own process: it shuts down exactly as on `/exit` (the same
  "Resume this session with" line, its terminal modes restored) in about a
  second, whatever its box holds. Typing `/exit` failed in two ordinary
  states: after a draft, `draft/exit` was SENT to Claude as a message; mid-
  turn, `/exit` was queued into the turn as text and left in the box after.
  Codex cannot be signalled: on SIGTERM or SIGINT it dies on the spot with
  its alternate screen, mouse tracking and kitty keyboard flags still on
  (read off `zmx history --vt`, whose head is the terminal's current modes),
  so the pane would be blank and every key garbage. Codex is typed out of,
  into a composer cleared first (the core's `relaunch.rs`, once
  `ZmxRunner.typeCodexQuit` and `CodexBoxClearer`): each key is chosen from
  a fresh screen read, Escape
  for a running turn, Ctrl+U a line at a time for a draft, Escape for a
  question's menu that Ctrl+U does not shift.
- **Codex's quit line and its Enter are two writes** (once `ZmxRunner.sendLine`).
  Sent as one, Codex read `/quit` and the Enter as a paste and kept the
  Enter as a newline: the line sat in its box, Codex kept running, and a
  handoff from it timed out (2026-10-18). Three seconds in, a box still
  holding the quit line (`prompt_box::box_holds`) gets one kitty-encoded Enter;
  it is never pressed blind, since after a quit the screen is a shell.
- **One serial loop per restart** (now a thread in the core; once
  `AgentRestartJob` with decisions in the pure `AgentRelaunch`). The first
  version ran a 0.5 s timer whose ticks
  overlapped (a screen read takes up to 2 s), sharing its counters across
  threads: a restart logged "finished ok=true" four times (2026-10-18), and
  two ticks could both type the resume. Each tick now runs after the last
  one finished, and only the job still current for the pane may finish it.
- **A draft or a question in the box is asked about, not thrown away.**
  Neither harness brings one back (a Claude draft was gone after SIGTERM and
  resume, claude 2.1.341), and the core's `compact::submit` already holds that a
  draft is not Zetty's to discard. The button asks the core off-main first
  (`CoreRequest.boxEmpty`, which reads a server pane's screen through the
  route too) and asks ("Restart Claude?"); the CLI without `--force` sends
  `keeping_input`, and the job reads the box and stops before anything is
  sent, with a sheet saying why.
- **One request, two front doors.** The core and zettyd answer `started`,
  `refused(why)` or `declined` (zettyd's: its `refused` error with the
  `BusyPaneGate.agentMidTurn` text), and never show UI. The button
  (`refreshAgentPane`, `restartFromGutter`) turns a refusal into the sheet
  and a `declined` into the busy dialog, then asks again with `force`; the
  CLI (`runCLIAgentJob`) returns the text, because a socket request never
  waits on a dialog. Failures after it started are still the sheet, which
  does not block the socket.
- **A pane restarting itself works because nothing is waited on.** The mod's
  command returns as soon as the CLI says `.ok`; `/exit` is typed a run-loop
  turn later, into a Claude that has finished the command. The mod passes
  `--force` since a slash command only runs once a turn has ended, while the
  hook state can still say `running` for a moment.

- **The pane is COVERED and the session is driven from OUTSIDE.** `zmx send`
  writes to a session's PTY whether or not a client is attached, so the quit
  line (`/exit` / `/quit`, as it was then) and then the resume go in
  through `ZmxRunner.send` while a `ReloadingOverlay` hides the churn; the pane
  is uncovered once the agent is back. (Claude is now ended with a signal,
  not a typed line; the covering is unchanged.) Two earlier versions were wrong in
  opposite directions: one RESPAWNED the pane, which lost the scrollback
  because a new `Surface` means a new session; the other typed into the visible
  pane with `registry.sendText`, which kept the scrollback but made you watch
  a TUI die.
- **The cover is a CHILD of the terminal view, never a sibling.** libghostty's
  surface is Metal/IOSurface-backed and composites over anything merely beside
  it, whatever the subview order says — the first version added the overlay to
  the pane container and it was simply not seen, so the `/exit` was watched
  being typed while the log reported a clean restart. A child of the surface
  does draw on top; it is the same trick `PathHoverTracker` uses for its
  ⌘-hover underline, which is the one other thing in the app that draws over a
  pane.
- **A frame must draw before anything is sent.** Adding the cover and sending
  in the same run-loop turn races the compositor, and losing that race looks
  identical to having no cover at all. `refreshAgentPane` forces layout and
  hops once through main before the first `zmx send`.
- **Nothing is detached and nothing is FREED, and that distinction is the whole
  reason this shape works.** Tearing a live preserved surface down is
  `ghostty_surface_free`, the call that disabled `free-background-panes-after`
  because it can block the main thread — see that section. Hiding a view costs
  nothing and `zmx send` does not care whether a client is attached, so the
  "detach, restart, reattach" behaviour is reachable without ever calling it.
  Do not "simplify" this into a prune-and-respawn.
- **The wait has TWO phases, and the second is why the overlay can be trusted.**
  Phase one polls until the OLD agent is gone, then sends the resume; phase two
  polls until an agent is back BEFORE uncovering, so the placeholder never
  lifts onto a bare shell. On timeout in either phase nothing further is sent —
  a resume landing in a still-running agent is not a restart, it posts as a
  chat message, the same rule restart recovery follows for a cancelled
  shutdown.
- **"Gone" means the SHELL is positively back in front**
  (`ForegroundProcess.foreground` → `.shell`), never "the agent was not
  seen". A failed `ps`, a session pid that no longer names the shell, or an
  exited agent not yet reaped all read `.unknown`, which waits; taking them
  for gone typed the resume into a running agent. Four unreadable ticks in a
  row look the session's shell up again, since a pane moved onto another zmx
  has a new one.
- **Each phase has its own budget**: 30 s to quit, then 60 s from the line
  being typed to come back. They once shared one 30 s deadline, so a slow
  quit left the resume a few seconds and a pane still loading was reported
  as not back.
- **A process existing is NOT a harness that has finished resuming**, and
  conflating the two is what made the cover look broken. The probe sees
  `claude` the instant it is exec'd — measured at 0.93s after the resume was
  sent — so uncovering on first sight put the shell still echoing
  `cd … && claude --resume …`, and then the harness's own boot screen, back on
  screen: precisely the churn the cover exists to hide. `ready_sightings`
  (`relaunch.rs`, 5 polls, 2.5s of CONTINUOUS presence) is what it waits for instead, which
  also makes it flap-proof.
- **And the harness's input drawn below the resume line**
  (`prompt_box::shows_input`). 2.5 seconds was not
  enough on claude 2.1.302: a handoff wake's cover lifted with Claude still
  loading and the typed line showed (Glen, 2026-10-17). Only the screen
  below the last line saying `resume` counts, since after `/exit` the old
  Claude's box is still in the scrollback. An agent seen but never drawn is
  uncovered at the deadline. The handoff wake's cover no longer reads the
  screen: it lifts on the pane's agent status changing (`hibernation-handoffs.md`).
- **The exit poll is 0.5s and BOUNDED (see the budgets above), deliberately faster than the 3s
  foreground probe.** This is a user-initiated wait, not a standing loop: one
  `ps` per tick until the agent goes, then it stops. Riding the probe instead
  would leave up to three seconds of dead air between the agent quitting and
  the resume being typed.
- **It refuses without preserve-sessions.** Exit is detected from the pane's
  foreground process via its zmx session; with no session there is no way to
  know the agent has gone, and guessing would type the resume into a live
  agent. An alert says so rather than failing silently.
- **`quit(for:)` returns nil rather than guessing** for opencode, aider,
  gemini and hermes. A wrong line leaves the agent running with a stray message
  in its prompt — worse than no button.
- **The button needs BOTH halves**: an agent the probe currently sees (something
  to quit) and an id (something to come back to). Requiring only the id would
  offer it on a pane sitting at a shell, where the quit line goes nowhere.
- **`AgentResume` is the ONLY place the grammar lives** — `quit(for:)` for the
  way out, `RestartRecovery.resumeCommand` for the way back, and `canRestart`
  requiring both. No separate `supports(_:)` list beside them, which would be a
  second thing to keep in step and would disagree the moment a harness was
  added.
- **The id comes from hooks first, then `AgentSessionLookup` — and the LOOKUP
  IS CACHED, because visibility cannot do filesystem IO.** Hooks name the pane
  exactly but fire only when the agent acts, so hooks alone covered 2 panes in
  11 on the reference workspace; a predicate reading hook state alone leaves the
  button absent from most panes that want it (shipped that way in 2f57b6d and
  fixed straight after). But the lookup reads harness transcripts off disk and
  the predicate runs per visible pane on every coalesced refresh, so resolving
  inline would be a main-thread filesystem scan several times a second — the
  `git` pill's mistake. `lookedUpResumeSessions` is filled off-main, retried
  every 10 s for a pane that found nothing (`resumeLookupRetryAt`), and
  released when the probe stops seeing an agent there or the pane is
  respawned, so a stale command can never outlive its process. A once-only
  lookup ran as Codex started, before it writes its session file (on the
  first message), and that pane never got the button. And since the cache is
  filled from chrome refreshes, which an idle pane may not get, a restart
  with nothing cached looks the session up itself, inside its job and before
  it ends anything (`findLine`); found nothing, it stops with nothing sent.
  The
  kind comes from the PROBE, never a stored `AgentState.kind`, which can be
  stale from the era when hooks matched by directory and once produced
  `codex resume <claude id>`.
- **It is on the TILE HEADER as well as the pane gutter, and the tile half is
  the one that matters here.** Tile mode replaces the pane area outright, so
  while the grid is up `rootContentView` holds no `LeafContainerView` at all —
  a pass that walks only it finds nothing, which is exactly why the button
  never appeared for a workspace that lives in tile mode (shipped that way in
  72aeb00). `updatePaneRefreshButtons` branches on `tileMode` and drives
  `TileGridView.updateRefreshButtons` instead. In the header it sits leftmost
  of the control cluster, away from `×`: a refresh ends the running agent and
  must not sit under a pointer that just missed close.
- **The button turns accent while a restart is in flight, then flashes the
  outcome.** `RefreshSpinner` (one helper, not a copy per host) tints the `⟳`
  glyph accent — static, NOT rotated: the spin was removed as tacky, and the
  Reloading cover already says the pane is busy — then flashes semantic green
  on a resume that landed or red on a timeout. Accent because accent means
  ACTIVE; the flash because the outcome belongs on the control that was
  pressed, not only in a dialog. A
  covering placeholder was rejected: the pane stays live through the whole
  restart, so a panel over it would hide the agent quitting, the resume being
  typed, AND the scrollback that going in-place exists to preserve.
- **An in-flight button is pinned visible.** The probe stops reporting the agent
  the instant it quits — which is mid-restart — so the ordinary visibility rule
  would hide the control halfway through its own restart. Both the gutter and
  the tile pass therefore OR in `relaunchingAgents[id] != nil`.
- **The button's visibility updates WITHOUT a rebuild.** The gutter is built
  once per `rebuildSurfaceNodeView`, but agents start and stop between
  rebuilds, so it would otherwise appear only after some unrelated structural
  change. `LeafContainerView.setRefreshVisible` is one boolean per visible
  pane, driven from the coalesced chrome refresh — it stays inside the pane's
  own view, exactly as the file tree does, rather than forcing a rebuild.
- **The resume comes back under the login the agent was RUNNING as, not the
  pane's spawn env.** After `zetty run <account>` the pane's shell still holds
  the account it was spawned with, so a bare `claude --resume` there reopened
  the conversation under the wrong login, and the lookup scanned only
  `~/.claude` / `~/.codex` when each account's config dir keeps its own
  transcripts. `AgentAccountResolver.harnessAccount` picks the login
  (`runningAccountID`, then `accountID`, each only if it belongs to THAT
  harness); `AgentSessionLookup.Target.configDirectory` scans its store; and
  `AgentAccountResolver.resumeLogin` says what the line must change — it
  compares the running login with the one the SHELL holds. An account the
  shell lacks is prefixed (`CLAUDE_CONFIG_DIR='…'` / `CODEX_HOME='…'`). The
  default login in a pane spawned on an account is the variable being ABSENT,
  so it is removed for the harness alone: `env -u CLAUDE_CONFIG_DIR claude
  --resume …`. Not an empty assignment — Codex refuses a `CODEX_HOME` that
  names no directory — and `env` rather than a subshell so the line is the
  same in any shell (it bypasses a shell alias for the harness, as `zetty
  run`'s own exec does). The spawn login adds nothing, since the shell already has it, and
  that way a hand-typed project env var is left alone. The cache holds the
  SESSION, not the line, so the account is read when the button is pressed.
  The probe's override-clearing skips panes with a restart in flight: the
  agent quits on purpose mid-restart, and clearing the override there would
  flip the chip back to the spawn account.
- A server pane (`Surface.onServer`) restarts the same way: every `ZmxRunner`
  call the job makes (`historyVT`, `send`, `sessionPIDs`) is answered from
  Zetty's server for a name `ZmxRunner.servers` owns (`zetty-server.md`,
  "Server panes").
