---
paths:
    - "Sources/ZettyCore/CLI/**"
    - "App/Sources/App/ControlSocketServer.swift"
    - "App/Sources/App/CLILink.swift"
    - "App/Sources/App/main.swift"
triggers:
    - "adding or changing a zetty CLI verb"
    - "changing the control socket or StatusSnapshot"
---

# Control CLI (zetty)

> Split out of `CLAUDE.md` / `AGENTS.md` (which stay under the agent context
> limit). This file is authoritative: edit it here, then run `hydra sync`.

The app hosts a Unix control socket (`~/.zetty/zetty.sock`, 0600,
line-JSON — `ControlWire` in `ZettyCore/CLI/`) and the `zetty` CLI drives
it. **The app binary doubles as the CLI** when invoked with a recognized
command (`main.swift` branches before AppKit starts); Settings (⌘,) →
Command Line installs a symlink at `~/.local/bin/zetty` (to the bundled
`zetty-rs` while `zetty-server` is on, which hands every verb the app
serves back to this binary; `CLILink`, `CLILinkTarget`). A standalone
executable also builds via `swift build` (`.build/debug/zetty`). All CLI
logic is shared in `ControlCLI` (ZettyCore, pure Foundation).

**The Rust `zetty-rs` (`Server/crates/zetty-cli`) mirrors these verbs** against
Zetty's own session server (`zetty-server.md`): a verb added, renamed or
reworded here changes there in the same change, its status keys included
(`Server/crates/zettyd/tests/status.rs` reads `ControlProtocol.swift`'s
`CodingKeys`, `zetty_model::keys` reads `KeyNotation.swift`).

Commands (see `zetty --help` for full grammar and agent notes):
- `status [--json]` — projects → tabs → panes: 8-hex pane ids, emitted
  titles, cwd, probed tool, agent status, focused pane.
- `send [--pane <id> | --cwd <path>] [--key <name>]… [--enter] [text…]` —
  inject text/keys into a pane's pty (tmux-style key names incl. C-a…C-z).
- `capture [--pane|--cwd] [--lines <n>]` — a pane's recent output via its
  preserved zmx session (`zmx history`).
- `view <path>[:line[:col]]` — open a file sensibly: text peeks in the read-only
  overlay at that line, anything else goes to its default app (see "Read-only
  file viewer"). No pane target (the overlay belongs to the window), and no
  preserved session needed — the agent-facing path into the viewer. Relative
  paths resolve against the CLI's own cwd (like `add-project`), so invoking it
  inside a pane resolves against that pane's directory. A fast verb: the read
  happens async after `handleOnMain` returns, so `.ok` means "accepted", not
  "rendered".
- `new-tab [--project <name>] [--focus]` / `split [--pane|--cwd]
  [--horizontal] [--focus]` / `break [--pane|--cwd] [--focus]` — create a
  tab / split a pane / break a pane into a new adjacent tab, in the
  BACKGROUND by default (active project + keyboard focus stay put, so an
  agent can reshape the workspace mid-type); `--focus` switches to the
  result. All print the new pane's bare id for command substitution.
- `add-project <path> [--name <name>]` — add a directory as a project
  (name defaults to the directory name; `--name` is stored as the project's
  own, like the sheet's Name field, so a settings save or relaunch keeps it)
  and make it active; the CLI
  resolves relative paths against its own cwd, and the path must be an
  existing directory not already used by a project. Prints the new
  project's first pane id.
- `remove-project <name>` — remove a project (case-insensitive), closing
  its tabs/panes and ending their zmx sessions; no confirmation dialog,
  and the last remaining project can't be removed.
- `update-clone <name>` / `merge-clone <name>` / `push-clone <name>` — bring a
  clone up to date with its source, land its work in the source locally, or
  push its branch to origin for a PR. All three are slow verbs (git runs off
  the main thread) and print a one-line summary; see `project-clones.md`.
- `scratch [--focus]` — open a project-less, ephemeral scratch terminal
  (rooted at home, never persisted) in the Scratch section, in
  the BACKGROUND by default; `--focus` switches to it. Prints the new pane
  id. `scratch-clear` closes and clears every scratch terminal at once.
- `config list|get|set|unset [--project <name|id>] …` (2026-12-23) — read and
  change settings through the running app: the config file's keys (one
  descriptor each in the config core's `descriptors.rs`), `ghostty.<key>`,
  `bind`/`copy-bind`, and with `--project` a project's (the core's project
  descriptors, `project-settings.md`). **Options come before the key; everything after the
  key is the value, flags included** (`parseConfig`), so an agent command
  keeps its own `--resume`. `set` with no value is usage (2); a refusal is 1
  with one line naming the key; `set` to the current value says "already".
  `--add` appends a line of a repeatable key, `set` replaces them all,
  `unset` removes them (or gives a key its default). JSON (`--json`, the
  `ConfigReport` shape): `{scope, project?{id,name}, settings[{key, value,
  effective, default, isDefault, kind, choices?, group, applies}],
  message?}`; `value` is what is stored (null: an override that follows),
  `effective` what is in force. `list` masks env values; `get env.<NAME>`
  prints one. **Remote run refuses every `config` request**, `list` and
  `get` included (Glen, 2026-12-22): settings, agent commands and env values
  stay each Mac's. **With no app running, `zetty-rs config` edits the file
  itself** (slice 2, `local_config.rs`): most keys, and `--project` for a
  project zettyd knows; Ghostty lines, bindings, color schemes and the
  project action keys need the app (`zetty-server.md`, the window verbs).
  The app refuses changes a window holds unapplied (an open
  Project Settings sheet, the Settings bindings or Ghostty editor's
  unapplied text), and checks Ghostty lines with libghostty before saving.
- `tiles [--on|--off] [--profile <name>]` toggles the grid. `tiles list|open|
  new|rename|duplicate|delete` manage the saved views, and `tiles attach|
  detach|split` edit one. Those three work on the active view (or `--view
  <name>`), take 1-based `--slot` numbers, and never bring the grid up. See
  `.hydra/rules/tile-mode.md` → "Scripting the grid".
- `hibernate (<name> | --space <name>) [--force] [--no-handoff] [--self
  <pane>]` · `wake (<name> | --space <name>)` — put a project away and bring
  it back. Each Claude or Codex pane leaves a handoff unless `--no-handoff`;
  the flag decodes with `decodeIfPresent ?? true`, so an older CLI that never
  sends it gets the default (unlike `force`, where silence must mean refuse).
  `--self` (project only) names the pane asking, which is not refused as busy
  and compacts itself; the answer is `.text` (`compact` / `none`) instead of
  `.ok`. See `hibernation-handoffs.md`.
- `restart-agent (--pane|--cwd) [--force]` — the pane's ⟳ button: restart
  its Claude or Codex on the same conversation. `.ok` means STARTED; the quit
  and resume run afterwards, in the agent core for a zmx pane and in zettyd
  for a server pane (asked off main, `runCLIAgentJob`). A turn in progress
  is refused unless `--force` (no dialog, per the rule below); unsent text or
  a question in the box stops the job before anything is sent, with a sheet
  on the host, unless `--force`. Target is required, like `close`.
  See `agent-pane-refresh.md`.
- `handoff (--pane|--cwd) [--to <name>] [--force] [--self] [--cancel]` —
  hand the pane's work to a fresh session on a brief its agent writes (the
  gutter's hand-off button). A slow verb: the request is typed into the
  agent before the answer, so a draft in its box is the caller's error; and
  it takes a fresh foreground reading (`takesForegroundReading`). `--self`
  answers `.text` with the prompt the asking agent submits. See
  `agent-handoff.md`.
- `edit [--pane|--cwd]` — open the pane's project root (a scratch pane's cwd)
  in the configured `editor`, Finder without one; `.text` says what it did.
  No menu: the per-pane Open button's picker is GUI-only.
- `remote list [--json]` · `remote open <machine> <project>` · `remote
  close` · `remote sign-in [--json]` — Other Macs from the command line
  (`remote-machines.md`). `sign-in` answers `.signIn(RemoteSignInReport)`
  off the accept queue (it waits for Tailscale's page) and prints the page
  with a QR code when stdout is a terminal. `list`
  answers `.remote(RemoteMachinesReport)`: each Mac's state as one word, the
  sidebar summary, address, last seen, workspace, and the shown project with
  its tab's pane ids or its placeholder. `open` is a sidebar click (it leaves
  the tile grid) and refuses a Mac that isn't online or a hibernated
  project. Neither changes a workspace on either Mac, so no busy gate.
  `scripts/remote-e2e.sh` is built on them.
- `remote run <machine> <verb> [args…]` — any verb on another Mac
  (`remote-machines.md` → "Commands from another Mac"). `runOnMachine`
  parses the verb with its own code under a task-local `transport` route and
  `remoteMachine`: each request is checked by `RemoteRunPolicy.refusal`
  (refused verbs, explicit targets, relative paths) and made portable, then
  sent as `remote-run` through `socketRoundTrip(_, timeout: remoteRunTimeout)`
  (130 s, above `RemoteCommandExchange.worstCase(dial: 3)`, pinned by
  `theCLIOutwaitsTheWholeExchange`). The app
  answers it off the accept queue (`remoteRunner` on `remoteQueue`), never in
  `handleOnMain`. `run`, `zmx`, `attach`, `remote` and `version` are refused
  in the CLI (they run in this process). Path verbs go through
  `requestPath`, which leaves `~` for the other Mac and refuses relative
  paths there. `remote run mini <verb> --help` prints the verb's own help:
  `asksForHelp` only looks before the verb for `remote run`.
  **A field added to an existing request must default to false, nil or
  empty** (or be encoded only when set): an older Mac's strict decode
  (`RemoteCommandDecoding`) lets an unknown key through only while it is
  unset, and would refuse every `remote run` of that verb otherwise.
- `focus (--pane|--cwd)` · `close (--pane|--cwd) [--tab]` · `reload` ·
  `quit [--kill-sessions]` (no dialog; the flag kills every preserved
  session first — full shutdown).
- **`wake` has `background`** (wire only; no CLI flag): wake without selecting
  the project, so another Mac's window can wake one here without moving this
  screen (remote-machines.md, phase 4). It is encoded only when true, and
  the plain CLI `wake` still switches to what it woke.
- **`close` never moves the window.** A pane or tab anywhere but on screen
  closes in the model (`TabList.closeTab(at:)`, or the tab's own `PaneTree`),
  so the selected project, tab and keyboard focus stay put; only the tab on
  screen closes through the GUI path, whose neighbour then shows. It once
  selected the target first, which jumped the window: harmless from this
  Mac's shell, wrong when another Mac edits this one from its window
  (remote-machines.md, phase 4). The model path frees surfaces through
  `pruneRegistry()`, since no rebuild runs. `remote-e2e.sh` checks it
  ("close elsewhere leaves the selected tab").

### A socket request never waits on a dialog

**Nothing handling a control request may call `NSAlert.runModal`.** The handler
runs on the main thread inside the socket's `main.sync`, so a modal there holds
the socket — every zetty command, from every agent, times out — until someone
clicks in the Zetty window. It happened: the morning ritual's cleanup ran
`scratch-clear` while its own claude was still busy, `closeAllScratchTerminals`
raised `confirmClosingBusyPanes`, and the CLI froze for everyone.

- **An alert nobody asked for is a sheet, not a modal (2026-12-23).** A
  check that fails on its own while a request builds a pane (libghostty
  rejecting the config, the bundled zmx missing) goes through
  `AppDelegate.presentUnattendedAlert`, a sheet on the terminal window. With
  no window yet it stays unshown and the next check tries again. The
  rejected-config alert was a `runModal` until then, and a hand-edited
  Ghostty line hung `zetty status` behind it.
- **Destructive verbs refuse busy panes instead.** `close`, `remove-project`,
  `hibernate` (and `--space`), `scratch-clear`, and `quit` when it ends sessions
  (`--kill-sessions`, `--simulate-restart`, `--simulate-power-loss`, any
  scratch, or a project that does
  not preserve sessions) answer with `BusyPaneGate.refusal` — "N busy panes:
  <id> (<command>), … — pass --force to close them anyway" — through
  `TerminalViewController.cliRefusal(closing:force:)`. Busy means what the
  dialog means: anything but a bare shell in the foreground probe. `--force`
  goes ahead without asking.
- **Busy is read FRESH for each gated request, not from the probe's map.**
  `foregroundBySurface` is refreshed by `pollForegroundAgents`, which skipped
  every tick while Zetty was not the active app (now: while no window is on
  screen), so it can be frozen exactly when agents and scripts call the CLI. It happened (Oct 2026): with an editor in
  front, a pane's `sleep 900` read as a bare shell, and an unforced `zetty
  hibernate` (and the mod's `/z-hibernate`) killed it. Now the socket
  queue takes one bounded `zmx list` + `ps` (3s each,
  `readForegroundForRequest`) for any request with
  `ControlRequest.refusesBusyPanes`, hands it to `cliRefusal` as
  `cliForegroundReading`, and clears it after. **The clear is
  `main.async`, never `main.sync`:** an unforced `quit` is gated too, its
  handler has already queued the terminate, and `applicationWillTerminate`
  then stopped this server with a `queue.sync` onto the socket queue, so a
  sync clear deadlocked the app on every unforced `zetty quit` (caught in the
  isolated test app before it shipped). A pane with no preserved
- **Stopping the server never waits for the socket queue (2026-11-14).**
  The same deadlock came back from outside: a `zetty accounts --json` (any
  handler inside `DispatchQueue.main.sync`) arriving while main was in
  `NSApp.terminate` waited for main, and main's `stop()` waited for the queue.
  Glen's app logged "quit: reason ordinary" and hung with no socket during
  the b0ed43e install. `stop()` now unlinks the socket at once (only one this
  instance bound) and closes the listener with `queue.async`;
  `ReleaseGuardTests` fails on a `sync` in it. Reproduced on demand by pausing
  a test copy in `applicationWillTerminate` under lldb (an ad-hoc copy with
  `get-task-allow`), sending `accounts --json`, and resuming: the old build
  hung, the fixed one exited in 0.5 s.
- A pane with no preserved
  session still falls back to the map (`BusyPaneGate.command`). A `ps` that
  fails or times out refuses with `BusyPaneGate.unreadable` rather than
  guessing idle. The GUI keeps the map: its dialog only runs while Zetty is
  active, when the map is current.
- **The check comes before anything moves.** `closePane` works out whether it
  will take the pane or its whole tab first; `hibernate --space` is all or
  nothing, because a Space half-hibernated by a refusal is worse than none.
- **The GUI keeps its dialog.** `closeAllScratchTerminals(_:)` (menu, palette)
  still confirms; the CLI goes through `clearScratchTerminals(force:)`. GUI
  callers of the CLI-shaped helpers (`endTileSession` → `closePane`, the
  sidebar's and palette's Space hibernate) pass `force: true`, having either
  asked already or never asked before.
- **`isServingControlRequest` is the backstop.** `AppDelegate` sets it around
  `handleOnMain`, and `confirmClosingBusyPanes` returns false (Cancel) without
  showing anything while it is set, logging the refusal. A new CLI path that
  forgets the gate therefore fails closed instead of freezing the socket.
- **Verbs that took no arguments now parse them.** `scratch-clear --bogus` and
  `quit --kil-sessions` used to ignore what they did not recognise and act;
  `parseFlags` rejects it with exit 2. `wake --force` is an error, not part of a
  project name.
- `force` is decoded with `decodeIfPresent ?? false`, so an older CLI that
  never sends it gets the refusal: silence reads as "not forced". Tests:
  `CLIForceTests` (gate, flag → request for every gated verb, unknown flags
  send nothing, wire round-trip). The handler wiring itself is in
  `AppDelegate`/`TerminalViewController`, which no test target hosts.

### `--help` never acts

**`ControlCLI.run` answers `--help`/`-h` for every verb BEFORE dispatch**, wherever
the flag sits among the verb's arguments, and returns 0 having touched nothing —
no socket, no file. Each verb used to parse the flag itself, and the ones that
did not ACTED: `scratch-clear --help` cleared every scratch terminal on the
machine of an agent that was only reading the usage, and
`quit --kill-sessions --help` would have killed every session. Rules that keep
it that way:

- **`ControlCLI.verbs` is the one list of verbs**; `recognizes` reads it, and
  `CLIHelpTests` runs every entry as `X --help`, `X <acting args> --help`,
  `X --help <args>` and `X <args> -h` through a recording transport, asserting
  no request is sent. A new verb must be added to `verbs`, to `commandHelp`, and
  to the test's `actingArguments` (a test fails until it is).
- **Every verb has its own help** (`help(for:)`): usage, what it does, its flags,
  and a last line saying whether it destroys anything — `DESTRUCTIVE: …` for
  `remove-project`, `hibernate`, `close`, `scratch-clear`, `quit`. Not the whole
  usage dump: an agent asking about one verb should not have to find it.
- **Don't re-add per-verb `--help` cases** in the parsers. They are unreachable,
  and a copy that drifts is how the bug started. `parseTiles` still returns
  `.help` because it is a pure, separately tested parser.
- **The exceptions are `run` and `zmx`**: only the word right after the verb
  is checked. Everything after `run`'s account name belongs to the harness, so
  `zetty run work --help` execs the agent with `--help` — its own help; and
  everything after `zmx` is zmx's, so `zetty zmx list --help` is zmx's help.
- **`zetty zmx <args>`** execs the bundled zmx, or the binary a named
  session's daemon runs, with the arguments unchanged; the app need not run.
  The app binary sets `ControlCLI.zmxResolver` (`ZmxBinaries.resolveForCLI`);
  ZettyCore only execs. See `session-preservation.md`, "The bundled zmx".
  **Except `zetty zmx migrate`**, which is Zetty's own verb, not zmx's (zmx
  has no `migrate`): `runZmx` routes it to `runZmxMigrate` before the exec,
  and its `--help` is Zetty's (`asksForHelp` checks every argument after
  `zmx migrate`). It needs a target, `<pane>` or `--all` (no default pane:
  `--force` ends a busy program), sends `zmx-migrate`, and the app answers
  `.zmxMigration(ZmxMigrationReport)` from the socket queue (a slow verb:
  it probes and reads agent stores off main) before any pane moves. `--json`
  is decided in the CLI. Exit 1 when a named pane was left. Refused over
  `remote run` (`RemoteRunPolicy`).
- **`zetty migrate [--all | --project <name> | <pane>] [--force] [--dry-run]
  [--json]`** sends `migrate` (`ControlRequest.serverMigrate`); no target is
  `--all`, and two targets are a usage error (exit 2). The app answers
  `.serverMigration(ServerMigrationReport)` from the socket queue (a slow
  verb) before any pane moves; the CLI and the socket both wait
  `ServerMigration.serverStartWait` + 30 s, since the answer may follow
  turning the server on and a switch per project. Exit 1, with the reason on
  stderr, when a project couldn't be switched or a named pane was left.
  `--asker <pane>` (internal: added by the app for a `zetty-rs` caller)
  names the pane never to move, over `$ZETTY_SURFACE`. Refused over
  `remote run`. With `zetty-server` on, `zetty-rs`
  forwards it to the app (`app_verb("migrate")`, `ServerAppCalls.verbs`).
  The rules of the move are in `zetty-server.md`, "Server panes".
- **`zetty move <project> --to <mac> [--dry-run] [--force] [--brief <file>]
  [--json]`** sends `move` (`ControlRequest.moveProject`); **`zetty move
  --resume <project> [--json]`** sends `move-resume`; the other Mac's app is
  sent `move-in` (`moveIn(id, check, path)`) through `remote run`'s channel.
  All three are answered by `ControlSocketServer.moveRunner` on the socket's
  concurrent remote queue, never the serial one (a move may take an hour),
  reply first: a move parks its project after the CLI has its answer. The
  answer is `.move(MoveOutcome)`; the exit code follows `outcome`
  (`MoveOutcome.exitCode`: 0 moved, planned or resumed; 1 refused or failed;
  3 uncertain; 2 usage), with the reason on stderr when not 0. The CLI's
  socket waits `ProjectMove.callLimit` + 30 s. `--brief` is read by the CLI
  (≤ 1 MiB, UTF-8). The asker is `$ZETTY_PANE`, else `$ZETTY_SURFACE`, read
  through the task-local `ControlCLI.environment`; `remote run … move` sends
  none, and an explicit `--asker` is refused remotely. `zetty-rs` forwards
  it to the app (`app_verb("move")`). The flow is `project-move.md`'s.
- **A bare `-h` or `--help` token is never data.** `zetty send ls -h --enter`
  prints send's help rather than typing `ls -h`; quote it with other text
  (`zetty send 'ls -h' --enter`) to send it.
- **The seams are task-local** (`ControlCLI.$transport`, `$helpOutput`), so a
  test binds them for its own task only and parallel tests cannot steal each
  other's traffic; nil means the real socket and stdout. `remote run` binds
  `transport` in the shipped CLI too, to send each request to the other Mac.
  `theTransportSeamDoesCatchARealCommand` guards against the help tests
  passing vacuously.
- **A task-local never holds a bare function**: they hold `ControlTransport`
  and `HelpSink`, structs around the function. Binding a task-local of a
  function type crashed every optimized build (SIGSEGV in
  `swift_task_localValuePushImpl`, Swift 6.3), so `zetty remote run` died in
  the release app while Debug and every test passed; the Release-build
  remote-e2e run caught it (2026-12-21). `noTaskLocalHoldsAFunctionType`
  (`ReleaseGuardTests`) fails on a new one. `swift test` runs Debug: a
  crash only the optimizer makes shows up only in a Release build
  (`swift build -c release --product zetty` reproduces it in seconds).

Errors go to stderr with exit 0/1/2; pane targets resolve by unique id
prefix, unique cwd, or default to the focused pane. Server handlers run on
the main thread (`ControlSocketServer` → `AppDelegate.startControlSocket` →
`TerminalViewController` snapshot/send/split/close/capture).

### A failed read is not the end of a request

**Socket IO on both ends goes through `ControlSocketIO`** (`readLine`,
`writeAll`). Both used to treat any `read`/`write` result <= 0 as the end of
the exchange. That holds for a healthy blocking socket, but an interrupted call
(EINTR) or a socket that turns up non-blocking (EAGAIN) fails at once. It
happened (v0.1.55, Oct 2026): a long-running app began answering `malformed
request` ~0.1ms after `accept`, before a CLI that encodes its request after
connecting had written a byte. When a request did get through, the reply stopped
at exactly 8192 bytes, one AF_UNIX send buffer, because the next `write` hit
EAGAIN and `writeAll` gave up. A `status --json` larger than that could not
succeed at all. Every verb failed for every caller, including the schedy
morning ritual.

- **Retry EINTR, wait out EAGAIN with `poll`, stop only on EOF, a hard error,
  or the overall deadline** (10s in the server, 30s in `roundTrip`, 250ms in
  `notify`). SO_RCVTIMEO/SO_SNDTIMEO stay set because they bound one blocking
  call. The deadline bounds the whole exchange.
- **The CLI encodes before it connects**, so the request line follows the
  connect at once. `roundTrip` still reads after a failed write, so an app that
  answered early with an error still gets to say why.
- Tests: `ControlSocketIOTests` covers a client that writes 150ms late to a
  non-blocking accepted socket, a read interrupted by a signal, the deadline,
  EOF, the cap, and a large write to a slow reader. The server itself is in the
  App target, which no `swift test` hosts, so it only calls these helpers.

### Dormant panes are the CLI's problem, not the caller's

A pane has no terminal behind it in two unrelated cases — its tab was never
viewed (shells spawn lazily, only for the ACTIVE tab of the ACTIVE project) or
its project is hibernated (panes deliberately freed). Both used to surface as
one message, `"has no live terminal yet — focus its tab first"`, whose advice is
actively wrong for the hibernated case: `selectProject` shows a dormant project
without waking it, so focusing changed `isActive`/`isFocused` and nothing else.
`status` exposed neither state, so a script had to guess.

Two halves fix it, both regression-tested:

- **`StatusSnapshot` reports why.** `Pane.handoff` (`writing` / `ready`, on a
  hibernated project's panes only, optional like `account`) says whether
  waking will start from a handoff. `Project.hibernated` + `Pane.live` (from
  `SurfaceRegistry.isLive`, which is the very predicate `sendText` guards on —
  `liveView` — so the flag can't disagree with whether a send lands; except
  that an awake Server Project's pane is live before it is shown, its
  session running on zettyd, `ServerProjectScope.isLive`, and `send` still
  builds its terminal through `ensurePaneIsLive`, which reads the registry,
  not this flag). Both
  decode via hand-written `init(from:)` defaulting to `false`, so an older
  standalone `zetty` build doesn't throw on a newer app's payload. Plain-text
  rendering lives in the pure `ControlCLI.statusLines` (`☾ name (hibernated)`,
  `-` per dead pane) so the markers are unit-testable.
- **`StatusSnapshot` is also the remote-machines wire format** (a `snapshot`
  frame between Macs; `remote-machines.md`). `Project.id` (the project's UUID,
  `decodeIfPresent`) exists for that feed. Keep every new field optional on
  decode: a Mac on an older build must still read a newer one's snapshot, and
  anything incompatible needs a `RemoteProtocol.version` bump.
- **`zetty attach <machine>:<pane>` is the one verb that opens a network
  connection**, and it can't dial it itself: the connection must go through
  this Mac's Zetty device (zettyd's, which the app dials through), so it
  sends the app the internal
  request `remote-connect` (not a CLI verb, like `account-running`) and gets
  the connected descriptor back with the reply (`FDPassing`, off the serial
  accept queue; `remote-machines.md`, "Terminal connections"). It then relays
  this terminal to that pane. It is what a remote pane runs, built by
  `RemoteAttachTarget.relayCommand`, which accepts only a hex pane id and a
  numeric tailnet address because the command goes through `bash -c`. Its
  `--help` text is in `ControlCLI.swift` with the rest.
- **`ensurePaneIsLive(at:)` is the only place that knows the rule.** It wakes the
  project if needed, transiently selects that project AND the pane's tab (the tab
  half is load-bearing — waking alone leaves a background tab just as dead), then
  restores the caller's prior selection. Switching away does NOT undo the spawn:
  `allSurfaceIDs` covers every awake project, so `prune` spares the new pair.
  That's what lets a background verb return a genuinely live pane without
  stealing the view — the same select-then-restore shape `closePane` uses.

### Live means a SURFACE, not a view

**A terminal view is not a terminal.** libghostty creates a pane's surface (and
with it the pty and shell) only when the `AppTerminalView` lands in a window
with a non-zero size — `viewDidMoveToWindow` → `rebuildIfReady`, synchronously.
`registry.terminalView(for:)` alone makes a view and nothing else. `isLive` used
to test only `view is AppTerminalView` while `sendText` needed the surface, and
the gap was a real outage: `scratch --focus` with the tile grid up made the
scratch active BEHIND the grid, `rebuildSurfaceNodeView` drew the grid and never
showed it, and `focusedTerminalView()` then created its view unattached. `status`
said `live: true`, every `send` failed "has no live terminal", and a scheduled
agent pane (schedy) failed every weekday morning for a week and a half. Spec:
`docs/superpowers/specs/2026-10-04-agent-pane-dead-terminal-fix.md`.

- **Two predicates, and each caller picks deliberately.** `isLive` (view AND
  surface, via `TerminalViewState.surface` — `AppTerminalView.surface` is
  internal to libghostty-spm) is "can it take input": `status`, `send`,
  `ensurePaneIsLive`, resume spawning, Sessions' Ctrl-C. `hasTerminalView` is
  "does a view exist" and belongs to the tile spawn queue alone, whose job is to
  create the view so the GRID can show it — showing it is what makes the
  surface. Swap them in either direction and tiles sit on "attaching" forever,
  or `status` lies again.
- **`focusedTerminalView()` CREATES a view.** Calling it for a pane that is not
  on screen (anything behind the grid) mints exactly the unattached view above.
  It is harmless now that `isLive` is honest, but it is still the wrong pane to
  give the keyboard to.
- **In tile mode `ensurePaneIsLive` cannot select-then-restore** — the rebuild
  draws the grid, so selecting a tab shows nothing. It wakes the project in place
  and calls `spawnOffscreen`, which parents the view in a hidden host inside the
  window and immediately takes it back out. The surface survives leaving the
  window (that is what keeps every background tab's shell alive), and wherever
  the pane is shown later re-parents it. Normal mode keeps select-then-restore
  and only falls back to `spawnOffscreen` when that still left the pane dead.
  It spawns the pane asked for, not every pane of its tab.
- **`--focus` with the grid up means a TILE.** `split`, `break` and `focus`
  already went through `focusPaneInTiles`; `scratch --focus` and
  `new-tab --focus` now do too, and a scratch made that way is NOT made the
  active project. Its slot is marked `scratch` and resolves by tab id (see
  `tile-mode.md` → "Scratch terminals in a tile").

Adoption: `send` always (which also fixes ordinary never-viewed background
panes); `new-tab`/`split`/`break` when the target project is hibernated;
`focus` wakes and *stays* (switching is its purpose). `close` needs nothing — it
already worked against a dormant project. **`capture` deliberately refuses**
rather than waking: hibernating killed the zmx session it reads, so a wake would
spawn a fresh empty shell in exchange for nothing.

A freshly spawned shell can't read its pty for a moment (a new zmx session plus
the scrollback-restore wrapper can take seconds), so a `send` that had to spawn
the pane defers delivery by `spawnGracePeriod` — the same constant, now shared,
that template startup commands use. Exit 0 therefore means "delivered or
queued". The pty buffers the text, so slow shells still get it.
