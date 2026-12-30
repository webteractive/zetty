---
paths:
    - "Server/**"
    - "Bridge/tailnet/**"
    - "App/Sources/ZettyServer/**"
    - "App/Tests/ZettyServerTests/**"
    - "App/Sources/App/ServerServiceRunner.swift"
    - "Sources/ZettyCore/Server/**"
    - "scripts/build-server.sh"
commands:
    - "zettyd "
    - "zetty-rs "
    - "zetty-holder "
    - "Server/scripts/fetch-ghostty.sh"
triggers:
    - "changing Zetty's own session server (zettyd), its holders or the zetty-rs command"
    - "replacing zmx with Zetty's server"
---

# Zetty's session server (Rust, `Server/`)

> Design: `docs/superpowers/specs/2026-12-19-zetty-server-design.md` (local,
> approved 2026-12-19). This file is authoritative for how the code stands.

## Status

Phases 1 to 6 and 7a to 7p are built. The app carries the server, and new
panes of a project opted in run on it; every other pane still uses zmx.
With `zetty-server`, `zetty-serve` and `zetty-remote-machines` all off (the
default) it runs no server code and starts nothing; with only Other Macs on,
zettyd runs to hold the Mac's Zetty device but serves no session protocol
and no pane runs on it. Built: holders, the supervisor, the CLI, the workspace the server
owns, crash-safe state, screen checkpoints and rebuilding panes after a
reboot, client-owned panes, agents (hook reports, status, resume after a
reboot, restart in place, accounts per server), and reach (SSH relay, a
Tailscale node behind the `tailnet` feature, Join and Dial, `--server`),
the app's `zetty` verbs in `zetty-rs` (below), protocol N/N-1, and the
per-user service (LaunchAgent / systemd unit), `zettyd setup` (Claude
hooks, Codex notify, the mod), and the Linux tarball, installer and `zettyd
update`, hibernate with handoffs (7a) and the app link that forwards the
window verbs to an attached app (7b), and the server's half of switching
a project over and back (7c: the app's project format, panes that live in
zmx or the app, `import-project` / `export-project`), and the app's client
library behind a C ABI (7d, `zetty-client`), and the app carrying the server
(7e: built with the app, bundled, `ZettyServer.framework`, the `zetty-server`
setting), and new panes of an opted-in project on the server (7f, "Server
panes" below), at parity with zmx panes (7g), and the permissions screen
(7h, "Permissions" below), and the server updating with the app (7i), and
switching a whole project over and back from the app (7j, "Switched
projects" below), and the app answering `zetty-rs`'s window verbs (7k),
and `zetty` being the bundled `zetty-rs` while the setting is on (7l,
"The `zetty` command" below), and the app shipping the server with its
Tailscale node and signing it in from Settings (7m), and other machines'
servers in the sidebar, over the tailnet (7n) and SSH (7p), and Other Macs
through the server (2026-12-26: one device per machine, below). Glen's
rulings: (2026-12-26, replacing 2026-12-19's "the server keeps a tailnet
node of its own") the app and the server share ONE Zetty device per
machine, held by zettyd, and the Tailscale app is never touched;
(2026-12-19) `zetty` is zetty-rs only while the setting is on; zmx stays
bundled as the fallback whenever it is off.

## The `zetty` command (7l)

- The app bundles `zetty-rs` in `Contents/Helpers` (`build-server.sh`,
  signed `co.webteractive.zetty.cli`). While `zetty-server` is on,
  `~/.local/bin/zetty` points at it (`CLILinkTarget`); `CLILink.follow()`
  repoints a link that is this build's, in either form, whenever the
  setting is applied, and one left dangling at a Zetty app that moved or
  was deleted (`shouldRepoint`); it never makes one the user did not
  install, nor takes over another tool's link or a Zetty still there.
- A `zetty-rs` inside an app bundle (`handoff.rs`: its canonical path is
  `<x>.app/Contents/Helpers/zetty-rs`) `exec`s `<x>.app/Contents/MacOS/zetty`
  with the same arguments for every call that is local (no `--server`
  before a `--`, `ZETTY_SERVER` unset or `local`) and not one of its own
  verbs (`session`, `servers`, `permissions`, `hooks`, the hidden `hook`
  that installed hooks run, `import-project`, `export-project`). So every
  other verb behaves exactly as the app's command, `zmx` included, and
  app-owned projects stay visible: zetty-rs alone only sees the server's
  workspace. The agent verbs are the exception (7l as changed by the
  agent-core spec, 2026-12-29): they go by where their target lives (next
  bullet), so a server pane's is zettyd's whether or not the app runs.
  `config` too: it goes to the app only while the app is running
  (`app_running`), else zetty-rs edits the config file itself (the
  window-verbs bullet below). A missing app is exit 3, naming its path.
  The top-level help (`-h`/`--help`, no verb) runs the app's help as a
  child, then lists zetty-rs's own verbs (not the hidden `hook`), with the
  app's exit code.
  Anywhere else (Linux, `target/`) it never hands off.
- **The agent verbs go by where their target lives** (`handoff::route`):
  `handoff`, `restart-agent`, `hibernate`, `wake`, `scratch` and
  `scratch-clear` read the local zettyd once (`GetWorkspace` and
  `GetSettings`, 1 s, `ROUTE_WITHIN`) and stay with zetty-rs when their
  pane (`--pane`, `--cwd`, else `$ZETTY_PANE`) is one zettyd holds, or
  their project (the first positional) has every pane on this server; the
  scratch verbs stay while no app is attached. A pane in zmx or the app,
  a project zettyd does not know, or zettyd unreachable goes to the app as
  before, whose command says when Zetty is not running.
- `ZETTY_BIN` (hooks, the mod) stays the app's binary.

## Shape

- `zetty-proto`: frames `[u32 BE length][u8 kind: 0 control JSON, 1 output,
  2 input][payload]`, at most 16 MiB; `Msg` (serde, `"type"` tag);
  `negotiate` (protocol 1; every build speaks `supported(PROTOCOL)`, its
  own version and the one before, so a machine one release behind still
  works; `PROTOCOL` rises only for a change an older build cannot read; a
  refusal reaches the client as `client::VersionMismatch`, which the CLI
  turns into which machine to update, exit 1; whoever greets a **holder**
  (`Conn::to_holder`, `over_to_holder`) offers `HOLDERS`, every version
  since 1, because holders outlive updates: each build must keep speaking
  all of them to a holder); a message a build does not know
  decodes as `Msg::Unknown` and is answered `Unsupported`, never by closing
  the connection (a newer client on an older server); `valid_name`
  (`^[A-Za-z0-9._-]{1,64}$`, not `.`/`..`); `local` (socket and meta file
  names, the `sun_path` limit, the private-directory rule); `VERSION`.
- `zetty-holder`: one process per session. The pty, the program's process
  group and a libghostty-vt terminal (10,000 lines of scrollback, and a
  10 MB memory cap, Ghostty's own default: libghostty's default byte cap is
  one page, about 1,000 short lines), served on
  `<holders>/<name>.sock` beside `<name>.json` and `<name>.lock`. One thread, `poll`, nothing
  blocks. Clients get the screen so far on attach, then the stream.
- `zettyd`: the supervisor. Spawns holders, finds them again on start (asks
  each for Info, 1 s including the hello), answers
  List / Create / Resolve / `To { name, msg }` (Info, Capture, Kill passed to
  that holder), Join / Dial / Peers / the tailnet messages (Reach), and
  `Busy` (which of some panes run a program in front, read fresh from
  each holder through `HolderPane::foreground`, 2 s each, answered in the
  order asked; a front that cannot be read, a stopped holder included, is
  busy as "unknown"; with `hibernating` an idle Claude with nothing of its
  own running is left out, the core's `hands_off_quietly`; `close`,
  `remove-project` and `hibernate` refuse busy panes in the core's
  `busy::refusal` words, the app's `BusyPaneGate`, unless `--force`), `OpenProject` (the folder is made and `git init`ed on the server's
  machine, so `new-project` over SSH makes it there; an absolute path, and a
  relative one only from the local CLI), `AppRequest` (forwarded to
  the attached app, below; "no Zetty app is attached" without one), and
  `GetStatus`: the app's `StatusSnapshot` keys (`status.rs`; no view
  state, so `isActive`/`isFocused` are false and `space`, `layout`,
  `tiles` absent), `tool` asked of each live holder at once (1 s each).
  `tests/status.rs` reads the app's `CodingKeys` from
  `ControlProtocol.swift`, so a key either side renames fails it.
- `zetty-model`: the workspace as content only (projects, tabs, split trees,
  panes; no I/O). `Workspace::apply(Edit)` changes it, bumps `seq`, and
  reports the panes whose sessions start (`created`) and end (`removed`). A
  pane's session is `p-` and 12 hex digits of its id; a split inherits the
  owner of the pane it splits. View state (focus, zoom, sidebar order, Spaces)
  stays in each app.
- **In the app (7e).** `scripts/build-server.sh $ARCHS` (the
  `ZettyServer` target's "Build the server" phase) cargo-builds `zettyd`,
  `zetty-holder` and `zetty-client` for each architecture (no features;
  libghostty-vt cross-built by Zig into `Server/.ghostty-<arch>` for the one
  that is not this Mac's) and lipos them into `Derived/server`, with the
  header and a module map (`ZettyClientC`); a stamp skips it when `Server/`
  is unchanged. `ZettyServer.framework` wraps the C ABI
  (`ServerConnection`, `ServerStream`; the C module is an `internal import`,
  but whoever imports the framework still needs `Derived/server/include` on
  `SWIFT_INCLUDE_PATHS`, as without library evolution a client loads a
  framework's internal imports too). Its tests (`tuist test
  ZettyServerTests --no-selective-testing`) run a real `zettyd` from
  `Derived/server`. The app bundles `Contents/Helpers/zettyd`
  (`co.webteractive.zetty.server`) and `zetty-holder`
  (`co.webteractive.zetty.session`, with the app's privacy entitlements:
  macOS charges a disclaimed pane program to it). `zetty-server`, or
  either Other Macs setting (`configuration.md`), installs that `zettyd` as
  the LaunchAgent, after writing what it serves (`zettyd serving`); a copy
  run under another home (the isolated test app) gets a label and folders
  of its own (`ServerService.identity`, `isolated-test-app.md`), and with
  all three off only a unit running an app's helpers is removed (what it
  serves written both off first), never one installed by hand. With it on and the unit already running this app's
  helpers, each launch and config reload asks the server its build
  (`GetVersion`, `zetty_proto::VERSION` with the commit) and compares it
  with the bundled `zettyd --version` (`ServerService.upkeep`): another
  build, a server too old to know the question (it answers `unsupported`;
  any other error leaves it alone, or it would restart at every launch),
  or one on a protocol the
  update dropped (it refuses the hello: `zc_connect_within` hands back the
  version it speaks, `ServerVersionMismatch`) is restarted, only while
  `service status` ends ", running" (a zettyd run by hand on the socket is
  not the job's to restart) (`service
  restart`, `kickstart -k`: a new supervisor, the holders and their panes
  untouched); a plist on disk whose job is not loaded is installed again
  (so a `launchctl bootout` by hand lasts only until the next launch or
  config save: the `zetty-server` setting is the off switch);
  a server that does not answer is left to launchd. `build-server.sh
  --check` (run by `package.sh --preflight`, before a release bumps)
  names a missing Rust target or the wrong Zig (only `Server/mise.toml`'s
  pin builds libghostty-vt; Homebrew's 0.16 fails with a Zig backtrace)
  without building. The self-updater
  requires `ZettyServer.framework` and both helpers in a staged bundle.
- **Switched projects (7j).** Project Settings → **Server Project**
  (`Project.serverOwned`, saved in the workspace like Server Panes; Home
  too, never scratch) sends `ImportProject` with each pane's place
  (`ServerPanes.elsewhere`: a pane not on the server is in zmx when there
  since launch, opened off the server since (`startedOffServer`, so the save
  after the switch, which turns Server Panes on, keeps it zmx), or new while
  Server Panes is unticked (`inZmx`); the rest
  the app's, a server pane with no holder yet too (not opened since it was
  made: the server would start its own shell for it, not the app's command
  and environment); the marks count in the sync's "changed" test, so one
  updates once the pane opens) and turns on Server Panes (switching back turns it off; a
  Server Panes change in the same sheet save wins); nothing changes
  unless the server agrees. **The app keeps editing its own layout** (a
  ruling: the spec has the server own it; the app drawing the server's
  workspace is later work): after each save `ServerProjectSync` encodes
  every switched project off main and sends each whose JSON changed
  (`ReplaceProject`, which starts and ends nothing, costs no write or
  broadcast when it leaves the server's copy as it was (the app's JSON
  carries view state the server drops), and keeps each pane's agent: only the server records
  it, and losing it loses the resume after a reboot), imports one the
  server lost (`not_found`), and releases one removed. One refused as
  `exists` (a pane moved in from another switched project the server
  still holds there) is sent again after the rest (`sendAll`). Every project handed
  over is kept in `server-projects.json` beside `workspace.json`
  (`ServerProjectRecord`), so one removed before its release reached the
  server (a quit, the server down) is released at a later sync; a project
  mid-switch is left alone until main marks it (`settle`). A switch-on
  records the project before its import goes out
  (`ServerProjectRecord.switchOn`): an import that timed out (3 s) may
  still have reached the server, which finishes an edit it started, and
  only a recorded project is released when the app never took it as
  switched; an import refused as `exists` (that earlier switch) replaces
  the server's copy and succeeds; a refusal forgets it (2026-12-20 bug
  sweep). A send that
  fails is logged and retried at the next save; the app keeps working. A switched
  project's panes are forgotten from `ExistingPanes` as it is put away
  (`onProjectPutAway`, not at the next save, which a wake can beat), so
  they wake on the server. **After a reboot** the server rebuilds every
  pane of a switched project, zmx ones too: at launch the app attaches a
  pane on the server when its zmx session is gone and its server session
  runs (`ServerPanes.adoptedAfterRestart`, from the zmx launch scan and the
  holders' files; never a server call, the main thread does not wait).
  A pane the server had not rebuilt yet gets a zmx session, the app marks
  it so, and `ReplaceProject` ends the server's holder for a server pane
  newly marked elsewhere. Switching back releases it (`ExportProject` with
  `release`, every session running) and turns Server Panes off: a server
  pane stays there until it ends. An edit another client makes to a
  switched project while the app runs is overwritten by the app's next send.
- **Server panes (7f).** With `zetty-server` on, Project Settings →
  **Server Panes** (`ProjectRuntime.newPanesOnServer`, saved in the
  workspace, not the settings file: it is this machine's state) starts the
  project's NEW panes on the server; a pane in the workspace at launch
  keeps its zmx session or plain shell, and so does the pane the zmx
  auto-migration puts in its place (`ServerPanes.ExistingPanes`, fed by
  `onPaneReplaced`; the `zmxSessionLive` input of `ServerPanes.backend`). **`zetty migrate`**
  (`AppDelegate+ServerMigration`, plan in `ServerMigration`) turns
  `zetty-server` on through `zetty config`'s path if needed and, on or not,
  waits up to `serverStartWait` (20 s) for the server to answer (else
  nothing is switched: a pane moved onto a dead server loses its session),
  turns Server Panes on for any Server Project that had it unticked
  (`serverPanesOn`), switches every other project, Home included, with
  `setServerOwned(…, reportFailure: .toCaller)` one after another (a
  refused one keeps every pane in zmx; a hibernated one only switches, and
  `forgetZmxPanes` drops its panes from `ExistingPanes` so they wake on the
  server, as the server's import starts nothing for it), then queues the
  zmx move pipeline with target `.server` for each awake preserved pane.
  That replacement is NOT reported through `onPaneReplaced`, so `backend`
  puts it on the server; its launch is wrapped by `ServerPanes.replaying`,
  which prints the screen the zmx move captured under a faint `── moved to
  Zetty's server ──` and execs the pane's command (the file and the divider
  are positional arguments, never script text). A server move refuses, at
  the swap, a project whose Server Panes is off or a server turned off. The
  asking pane is never moved: the CLI sends it (`asker`, `$ZETTY_SURFACE`;
  through `zetty-rs`, `ServerAppCalls` adds `--asker` from the call's pane,
  `$ZETTY_PANE` else `$ZETTY_SURFACE`). The server target applies the typing
  rule in every mode: a pane typed in within 30 s is queued anyway and goes
  back in the queue each time it is still being typed in
  (`requeueTypedServerMove`). A pane already moved while a second run was
  deciding is reported as neither. Running it again moves what a rerun can
  (the hint is left out for `ServerMigration.permanentReasons`); a refused
  project or a named pane left exits 1 with the reason on stderr, which is
  all `zetty-rs` carries back. A server pane is
  `Surface.onServer` for good, setting off or not: never both paths.
  `SurfaceRegistry.surfaceBackend` gives it libghostty's in-memory backend
  and no `command`/`env`; `ServerPaneHost` opens its session
  (`p-<12 hex>`, created by `ServerPane.open` running the app's own
  `$SHELL -l`, never the server's, with the pane's env plus terminfo and
  Ghostty's shell integration set up as Ghostty does it,
  `ServerPanes.launch`: zsh by ZDOTDIR, bash by `--posix`, ENV and HISTFILE (not
  Apple's `/bin/bash`, which ignores ENV), fish and elvish by
  XDG_DATA_DIRS, nushell by XDG_DATA_DIRS and `--execute 'use ghostty *'`;
  each skipped when its files are missing, and the user's own ZDOTDIR, ENV,
  XDG_DATA_DIRS and HOME read from the pane's env before the app's; none
  with `shell-integration = none`; `GHOSTTY_SHELL_FEATURES` computed as
  libghostty does, `ServerPanes.shellFeatures`, so `no-cursor` holds) on
  the first resize, at that size, and feeds it. The stream goes to the
  holder directly, so the pane keeps working with the server stopped; a
  relaunch then cannot open it until the server is back (the pane says so,
  that `zetty-server` is off when it is, and retries every 2 s for a
  minute, then says a resize tries again, each resize restarting that one
  retry rather than adding another; what is typed meanwhile is dropped,
  never run later). Only a pane's first open creates its session: once
  attached, a connection that drops comes back to the same session, and
  one that has ended meanwhile (its `exited` lost with the connection, a
  killed holder) ends the pane rather than start a new shell in it. An
  input or resize whose write fails (its 10 s timeout) ends the stream,
  which reattaches: part of the frame may have gone, and the next one would
  be typed into the program (2026-12-20 bug sweep).
  Close, hibernate, `quit --kill-sessions` and `--simulate-power-loss` end
  the session, also for a pane not shown since launch (`ServerPaneHost`
  knows every `onServer` pane, not only built ones: registered at launch
  and again when zettyd wakes its project, since the hibernate let them
  go, `wakeProject`; the kill never waits
  behind an input stuck on a program that is not reading); a plain quit
  keeps it, and the relaunch reattaches with the screen. `capture` reads
  it from the server, built or not (`ServerProjectScope.readsFromServer`;
  a pane woken in the background was read from zmx and failed "no
  preserved session", so a resumed agent looked like an empty shell,
  2026-12-30), and `status` calls an awake Server Project's pane `live`
  before it is shown (`ServerProjectScope.isLive`); copy mode and path hover read the pane's own
  terminal (`readViewportText`), never a server call on main. The recovery
  checkpoint records it `unpreserved` (no zmx session to miss or
  snapshot), and recovery queues no agent resume for a server pane whose
  session is still alive (`ServerPanes.liveSessions`, read from the
  holders' files): its agent never stopped, and a resume would be typed
  into its prompt. A server pane closed or hibernated while zettyd is off,
  restarting or not answering is ended through its holder itself
  (`ServerPane.kill` falls back to `zc_kill`, `holders/<name>.sock`; each
  step bounded by its 5 s timeout, so a zettyd that accepts but never
  answers costs one timeout, not 65 s a name). At launch, with the setting on, `p-`
  sessions no pane and no server-owned project owns are ended
  (`ServerPanes.orphans`). **zmx's per-session paths reach server panes
  (7g)** through `ZmxRunner.servers` (`ServerSessionRoute`): the host
  registers each server pane by its zmx-shaped name (`zetty-<8 hex>`), and
  `ZmxRunner`'s `sessionPIDs`, `send`, `history`/`historyVT`, `kill`,
  `killAndWait` and `endSessions` answer those names from the server (the
  shell pid from the holders' files, typing through `zc_send`, which never
  attaches or resizes and writes to `holders/<name>.sock` directly, no
  zettyd call, so it works through a restart, screens through `capture`, ends through `kill` plus a
  wait for the holder to go). So the foreground probe (tool logos, busy
  checks), ⟳ / `restart-agent`, `handoff`, hibernate handoffs and the
  Sessions view work on server panes unchanged; a name the route does not
  own takes the zmx path as before. A closed pane goes through
  `ZmxRunner.kill` while its route still stands (the host only lets go,
  `ServerPaneHost.release`), so a Codex in a server pane is stopped first
  as in a zmx one, then the session ends through the server
  (`ServerSessionRoute.end`, which forgets the route), never `zmx kill`. Hibernate detaches the panes' streams
  first (a session ending under a link is never reopened) and forgets them
  once teardown is done. Another Mac opens a server pane through Other
  Macs as it does a zmx one, the served pty running `zetty-rs session
  attach` instead of `zmx attach` (`remote-machines.md`, "Server panes";
  refused until 2026-12-25). Clients refuse a socket another user serves
  (`local::check_own_peer`).
- `zetty-client` (7d): the app's client library, a `staticlib` behind a C
  ABI whose contract is the hand-written `include/zetty_client.h` (a C
  program built against it with `cc -Werror` runs in the tests, so a
  header that drifts fails them). Messages cross as the protocol's own
  `Msg` JSON, so a new message needs no new function. `zc_connect` /
  `zc_request` (blocking, serialized per connection, 65 s by default,
  `zc_set_timeout`); `zc_subscribe` (the current `WorkspaceChanged`, then
  every change) and `zc_attach` (`Resolve`, then the holder's socket
  directly, so a server restart does not cut it) each run one reader
  thread, the only thread that calls the stream's callback (kind 0 a
  control `Msg`, 1 output, 2 the end: once, always last). After
  `zc_stream_close` returns no callback runs (it joins the reader);
  called from inside the callback it returns at once. A close is not an
  end. NULL handles and strings are errors, never crashes. Replies carry
  no request id, so a request that times out or is interrupted kills its
  connection (every later call says to reconnect) rather than let a late
  reply answer the next one. `zc_conn_interrupt` / `zc_stream_interrupt`
  shut the socket down from outside the handle's lock (safe from any
  thread, never blocking); a close frees the handle and comes after every
  other call on it has returned. The header's "Threads" note is the
  contract the Swift side is written against. It depends on `zetty-proto`
  and `zetty-agent-core` alone (the blocking `client::Conn` lives in the
  first; `zettyd::client` re-exports it), so no tokio and no `tailnet`
  bridge reaches the app, whatever one cargo build unifies (`deps.rs` pins
  it). **The agent core for the app's zmx panes** (`core.rs`, over the
  core's `bridge.rs`): `zcore_open(config, host, on_event, ctx)`,
  `zcore_call` (blocking), `zcore_call_async` (answered on its own thread)
  and `zcore_close`. Requests (`CoreRequest`), replies (`CoreReply`),
  events (`seams::Event`, which gained `agent_status` and
  `hibernation_finished`; zettyd ignores both) and the host's messages
  (`HostRequest`: `process_table`, `session_pid`, `screen`, `send`, `kill`)
  are JSON tagged by `type`, one sample each in
  `zetty-agent-core/samples/` that `tests/samples.rs` round-trips (the
  Swift side reads them too). The host's reply is malloc'd and freed by
  the library. Every callback holds a read lock that `zcore_close` takes
  for writing after joining the async calls and cancelling the core's jobs
  (`Restarts`/`Handoffs::cancel_all`, each hibernation), so none runs after
  it returns. The board keys a pane by the app's UUID without hyphens,
  lowercased; replies and events give back the app's own spelling.
  On the Swift side `AgentCore` (ZettyServer) wraps it: `CoreRequest`,
  `CoreReply`, `CoreEvent`, `HostRequest`, `HostReply` mirror the JSON
  (their payload types are nested in `AgentCore`, since ZettyCore already
  has a `PaneFacts`, `AgentState` and `HandoffRecord`), and
  `AgentCoreTests` decodes every sample. `call` blocks and is refused on
  the main thread; `close` waits for calls in flight. The app's host is
  `ZmxPaneHost`: each answer is bounded by 2 s (ps, `zmx list`, the
  screen's last 64 KiB, `zmx send`, SIGTERM). Its writes never
  raise SIGPIPE (`SO_NOSIGPIPE` at each hello on Apple, `MSG_NOSIGNAL` per
  send on Linux), since the app does not ignore the signal. Local servers
  only for now: attaching another machine's pane comes with the
  switch-over. **The config core rides the same handle** (slice 2):
  `zcore_open` also opens zetty-config's `ConfigCore` with the app's
  config file and support folder, and `zcore_call` gives a request whose
  `type` is in `ConfigRequest::TYPES` to it. A pure one (`is_pure`: it
  computes and touches no file or lock) may run on main (`configPure`);
  the rest read or write files and run off main (`configCall`,
  `configCallAsync`), save the launch load and the few the app waits for
  on purpose (`configWaiting`, which never needs main to answer). Its
  `config_changed` events come through `on_event`. Its questions for the
  window (the Window seam: `trust_commands`, a repo's startup commands)
  go to the host as `{"type":"window","ask":N,"request":…}`, answered
  `shown` at once; the person's answer comes later as a `window_answer`
  request. One sample per type in `zetty-config/samples/`, round-tripped by
  its `tests/samples.rs` and Swift's `ConfigBridgeTests`.
- `zetty-cli` (binary `zetty-rs`, to become `zetty` at the switch-over):
  the app's `zetty` verbs on top, raw sessions by name under `zetty-rs
  session …`; a pane is named by `--pane <prefix>`, `--cwd` or
  `$ZETTY_PANE` (`panes::resolve`; several matches are an error listing
  them; `$ZETTY_PANE` only counts for the local server). `send` checks
  every `--key` (`zetty_model::keys`, the app's `KeyNotation`, its test
  reading `KeyNotation.swift`) before it wakes or types anything, then
  writes text, each key (50 ms apart) and Enter (300 ms, the app's
  `enterDelay`) separately; a hibernated pane's project is woken first
  through `Wake` (resume, as `wake` does: a raw un-hibernate would start a
  bare shell, type the text into it and let the probe forget the
  conversation), then `send` waits for its session (10 s), for an agent
  pane's agent to be in front (15 s, or an error and nothing sent), and for
  it to draw (the screen changes from how it was when it came to the front)
  and then hold still (up to 4 s, the app's `resumeGracePeriod`): a screen
  merely still said nothing of an agent slow to start, and the text arrived
  before it read its input. `capture` of a hibernated pane is an
  error, not a wake. `split` follows the app's words: side by side by
  default, stacked with `--horizontal` (the app names a split by its
  divider; the model's `Dir` by how the panes lie, so `--horizontal` is
  `Dir::Vertical`). `--focus` on the pane verbs is an `AppRequest`; without
  an app it is a warning and the verb still succeeds.
- **Window verbs are the app's**: `view`, `focus`, `tiles`, `edit`,
  `reload`, `config`, `quit` and the Space verbs send `AppRequest { verb, args: {"argv": [...]} }` with the
  arguments as typed (the app parses them; `--help`/`-h` anywhere before
  `--` prints the verb's help here and sends nothing, except for `config`,
  where only a flag before the key does: after it, it is the value's) and print
  the app's `AppDone.output`. With no app attached the server refuses them
  ("no Zetty app is attached to this server", exit 1), except `config`
  (since slice 2): with no app attached (`GetSettings` says) and none
  running, zetty-rs edits the config file itself (`local_config.rs`,
  through zetty-config's editors, so a key reads, sets and prints as the
  app's `zetty config` would, `--json` included). A key only the app can
  check (a Ghostty line, `prefix`/`bind`/`copy-bind`, a color scheme) is
  refused, naming the app. `--project` edits the app's
  `project-settings.json` for a project zettyd knows; its action keys
  (`layout`, `server-panes`, `server-project`) need the app. While the app
  runs unattached it is refused ("the Zetty app is running; its `zetty
  config` changes this"): the app's next save would overwrite the file.
  Aimed at another machine (`--server`, `ZETTY_SERVER`, `remote run`) it
  always goes to that machine's app and never edits this Mac's file.
- **`attach MACHINE:PANE` is `--server MACHINE attach PANE`** and `remote run
  MACHINE VERB …` is `--server MACHINE VERB …`, both rewritten in `main`
  before the target is set (with `--server` as well, refused); `attach`
  refuses a hibernated pane rather than waking it. `remote list` is
  `servers`; `remote sign-in` sends `TailnetLogin` to this machine's
  server.

## The CLI (`zetty-rs`)

The app's `zetty` verbs, run against the server (`ControlCLI.swift` is the
source of their words; `control-cli.md` says a verb change there changes
here too). How each is carried out:

| Verbs | Server message | Notes |
| --- | --- | --- |
| `status` | `GetStatus` | the app's `StatusSnapshot` keys, `cloneOf` included; a pane in zmx or the app shows `‹zmx›` / `‹app›` (`elsewhere` in `--json`) |
| `send`, `capture` | holder `Input` / `Capture` | `send` wakes a hibernated pane first; these, `attach` and `restart-agent` refuse a pane in zmx or the app, saying where it lives |
| `import-project FILE [--zmx BINARY]`, `export-project NAME [--release]` | `ImportProject`, `ExportProject` | the app's project format; see Switching a project |
| `new-tab`, `split`, `break`, `add-project`, `new-project` | `Edit`, `OpenProject` | print the new pane; `--focus` asks the app |
| `close`, `remove-project` | `Busy`, then `Edit` / `RemoveClone` | busy panes refused without `--force` |
| `hibernate` | `Busy`, then `Hibernate` / `CancelHibernate` | busy panes refused without `--force` (`--self`'s pane is not counted), unless one is writing its handoff (`GetStatus`): then "already being hibernated", as the app says first; prints `compacting N agents; …`, or for `--self` only `compact` / `none`; `--cancel` |
| `wake`, `restart-agent` | `Wake` / `WakePane`, `RestartAgent` | resume, `--fresh` or `--shell`; `--pane P` wakes the project as one pane, with `--handoff R`, `--fresh=claude\|codex` or `--shell`; a turn in progress refuses a restart; `restart-agent` prints `restarting` once it has started (`--force` also discards the box) |
| `accounts`, `run` | `GetAccounts` | `run` execs the harness here; local only |
| `permissions [--request KIND]` | `GetPermissions`, `RequestPermission` | the holder identity's Full Disk Access, Accessibility and Screen Recording, read (and asked for) by a holder zettyd starts disclaimed; `--request` may show macOS's prompt |
| `clone`, `update-clone`, `merge-clone`, `push-clone` | `Clone`, `UpdateClone`, `MergeClone`, `PushClone` | see Clones |
| `attach`, `remote …`, `servers`, `hook`, `hooks` | holder join, `Peers`, `TailnetLogin`, `AgentReport` | `machine:pane` and `remote run` are `--server` |
| `handoff` | `Handoff` | the server's own (no app needed); prints the app's words: `handing off`, `cancelled`, or for `--self` the prompt; `--brief-only` quits the agent and starts nothing |
| `scratch [--focus]`, `scratch-clear [--force]` | `Scratch`, `ScratchClear` | the server's own (no app needed); `scratch` prints the pane's short id, `scratch-clear` prints `cleared` and refuses busy panes without `--force`; `--focus` asks an attached app, ignored without one |
| `move` | `AppRequest` | the app's: it plans and sends through this server (`MovePlan`, `MoveSend`) and asks the other Mac's app to open what landed; the call waits `MOVE_CALL_TIMEOUT` (1 h, `app_call_timeout`), and a refused, failed or uncertain move keeps its output and exit status (`AppDone { failure, status }`); see `project-move.md` |
| `view`, `focus`, `tiles`, `edit`, `reload`, `config`, `quit`, Space verbs | `AppRequest` | the app's alone: forwarded to the attached app, refused without one (`config` then edits the config file itself, `local_config.rs`) |

- **The window verbs go to the app** because they act on its window or
  view state (focus, tiles, Spaces, the viewer), none of which the
  server holds. **The app link**
  (`app_link.rs`, 7b): this machine's app opens a local connection and
  says `AttachApp` (one at a time; refused over the relay or from a peer,
  `Refused`; a second app `Exists` until the first's connection ends).
  Each `AppRequest` is pushed to it as `AppCall { id, verb, args, origin }`
  (`origin` `local`, `relayed` or `peer`, for the app to weigh), and its
  `AppReply { id, output, error, status }` is the caller's `AppDone` or
  error (`status` is the app's `zetty` exit status: 2, a usage error, is
  `ErrorCode::Usage`, which `zetty-rs` exits 2 for, as clap does). A
  reply counts only from the connection the call went to. The app's
  connection ending fails its unanswered calls at once ("went away");
  a call unanswered after `APP_CALL_TIMEOUT` (60 s; `ZETTY_APP_CALL_MS`
  in debug builds, for tests) fails, and its late reply is dropped. A subscribed caller is still pushed workspace changes
  and statuses while its call waits (`Pushes::while_waiting`); other
  requests hold pushes until they are answered. The link is a dedicated
  connection: once attached it
  takes only `AppReply` (anything else, `Join` and `Dial` included, is
  refused), so a call never queues behind a request of the app's. The CLI
  waits `APP_CALL_TIMEOUT` + 5 s (zetty-proto's), so a slow app is the
  server's answer, not the CLI's socket timeout; a local caller adds `cwd`
  and `pane` (`$ZETTY_PANE`) to `args`; `--focus` sends `focus` with
  `{"argv": ["--pane", SHORT]}`, so the app runs `zetty focus --pane SHORT`
  (its own ids start with the server's 8 hex digits).
  **The Swift side (7k)**: with `zetty-server` on, `ServerAppLinkRunner`
  holds the link (`zc_app_link_*`, `ServerAppLink`; CLOEXEC, its own
  thread, reattaching 1 s after it drops and every 5 s while refused) and
  runs each call as this app's own executable in CLI mode, `zetty <verb>
  <argv…>` from the caller's `cwd` (`ServerAppCalls`), so a window verb is
  today's command against this app's control socket, byte for byte. The
  caller's pane does not reach it: no window verb reads `ZETTY_SURFACE`
  (only `run` does, and it is not one), so a verb with no target acts on
  the focused pane, as today. Its stdout is the reply; a failure's stderr
  (without "Zetty: ") the error; 55 s at most (`CommandCapture`, which
  also lets go of a child left holding the output). Four calls run at a
  time on an `OperationQueue`; a burst waits its turn without holding
  threads. `quit` is answered once it has run, like any verb, so a
  refusal (busy panes, bad flags) reaches the caller; the server counts
  the app's link ending while a `quit` is pending as that quit done. Only
  `local` calls run: `relayed` and `peer` ones are refused, since Other
  Macs keep their own path and `RemoteRunPolicy` until Tailscale moves
  into the server. A call that reached the app before its caller gave up
  (Ctrl-C, timeout) is still carried out. The link is dropped first thing
  in `applicationWillTerminate`, so the server fails new calls at once.
- **A pane is addressed** by `--pane <prefix>`, `--cwd <path>`, or
  `$ZETTY_PANE` on the local server; several matches are an error listing
  every one, never the first (`panes::resolve`). **A project** by its name
  (any case) or its id; two of one name are an error listing each id and
  root, never the first (`layout::by_name`).
- **The busy rule** is the app's `BusyPaneGate`: anything but a bare shell in
  front, or a front that cannot be read, is busy; the verb names each busy
  pane and needs `--force`.
- **Server text never reaches the terminal raw**: names, git's words in a
  clone summary, the app's `AppDone.output` and every error go through
  `output::printable` (`printable_text` keeps newlines and tabs), since
  with `--server` they come from another machine. Only `capture` and
  `attach` print pane content as it is, as the app does.
- Raw sessions by name stay under `zetty-rs session …`. `session new` on
  another machine's server sends no folder or command unless given, so it
  starts in that machine's home with its login shell: this one's folder and
  `$SHELL` may not exist there (found on beam, where a bare `session new`
  failed with "No such file or directory").
- **The CLI waits 65 s for a server's answer** (`REQUEST_TIMEOUT`, as
  the client library does; the hello still gets 10 s): an edit starts its
  holders one after another, 5 s each, and at 10 s the CLI reported a
  failure for a request that went on to succeed. Socket errors are said in
  words (`client::plain`), never "Resource temporarily unavailable (os
  error 35)".

## Rules that matter

- **A supervisor restart never touches a session.** Holders are their own
  processes; a local `attach` talks to the holder directly (only a remote
  one goes through `Join`, which a server restart does end). Tested by
  `an_attach_keeps_working_while_the_supervisor_restarts` and
  `a_local_attach_survives_a_server_restart`.
- **No answer is not proof a holder is gone; nobody listening is.** A
  holder may be stopped, busy or newer: one that times out stays listed
  from its meta file while its pid lives, and a `To` call to it returns
  Internal. A socket that is missing, or refuses connections while the
  holder's `<name>.lock` is not held, means the holder is gone even if its
  pid now belongs to another process (pids are reused, above all after a
  reboot): the scan sweeps its files and `To` forgets it. Each holder keeps
  `flock` on `<name>.lock` while it runs (closed on exec, so the program
  never holds it; `local::holder_running`), because a full listen queue
  refuses as a missing listener does: a holder stopped or not accepting
  collects every connection its callers gave up on (the probe's every 2 s),
  and on macOS the 129th is refused. Its own `bind` asks the lock too
  before replacing a socket. On Linux a full queue instead blocks a plain
  connect for ever, so every connect (`client::own_socket`) is bounded by
  its caller's timeout through `SO_SNDTIMEO` set before connecting
  (`a_stopped_holder_with_a_full_queue_is_kept`,
  `a_connect_to_a_full_queue_gives_up_in_time`, 2026-12-20 bug sweep). A
  holder of an older build keeps no lock and is judged as before. Asking
  takes the lock for a moment, so a holder starting under that name waits
  up to 200 ms for it before it refuses as already running
  (`a_lock_held_for_a_moment_does_not_refuse_a_new_holder`); a holder
  ending unlinks its lock before letting go of it, so one that gets a lock
  checks that the file it locked is still the one at the path, and opens
  it anew if not (`a_new_holder_locks_the_file_at_the_path_not_one_unlinked`).
  The connect's
  socket is made close-on-exec at once on Linux (`SOCK_CLOEXEC`), so a
  holder spawned meanwhile on another thread cannot inherit it.
  Ending a pane's session (`sessions::end`, a close, hibernate or wake's
  replace) forgets it only on `Exited` or nobody listening: a stopped or
  wedged holder whose kill times out stays listed while its pid lives
  (`a_kill_that_times_out_keeps_the_holder_listed`).
  `To` forgets only the holder it called (`remove_if` with the pid it saw
  first), never one started under the same name while the call ran
  (`a_kill_forgets_only_the_session_it_killed`, through
  `ZETTY_TEST_KILL_PAUSE_MS`). Tested by `a_stopped_holder_survives_a_supervisor_restart`,
  `a_holder_that_is_slow_to_answer_is_not_forgotten` and
  `a_dead_holder_whose_pid_was_reused_is_swept`.
- **Ending a holder names its pid** (`sessions::end(&SessionInfo)`), and
  ending and starting holders of one name are ordered by a per-name lock: a
  hibernate's background end that arrives after a wake started the pane
  again leaves the new holder alone.
- **macOS privacy grants reach pane programs** because each holder is spawned
  with `responsibility_spawnattrs_setdisclaim`: the holder, and every program
  in its session, is its own responsible process. `posix_spawn` also sets
  SETSID, CLOEXEC_DEFAULT (macOS), and every signal to its default.
- **The supervisor never ignores SIGCHLD.** It reaps the holders it started,
  by pid, every 0.5 s (`reap.rs`; `spawn_holder` adopts each), so an ended
  holder is a zombie for at most that long. Ignoring SIGCHLD (as phases 1–4
  did, with SA_NOCLDWAIT) makes every wait fail with ECHILD, and the server
  runs commands whose status it needs (`git init`, the clone verbs).
  `an_ended_holder_is_not_left_a_zombie` guards it.
- **A session takes the smallest size among the views shown** (2026-12-25,
  after the same session on two Macs drew a TUI for one screen on the
  other, the glitch zmx has). Each client's `Attach` carries its size and
  `shown` (default true); `Resize` updates the size, `Visibility{shown}` the
  flag. The session is the smallest width and the smallest height over the
  clients attached and shown; with none shown it keeps its size, and a
  client that leaves gives its size back. A hidden view never sizes it, so
  a pane in a background tab or a covered, minimized or other-Space window
  on one Mac leaves the other at its own size. `Attached{shared: true}`
  says the holder does this; an older holder (no `shared`) takes the size of
  the last attach or resize, and keeps doing so until its session restarts
  (hibernate and wake): holders outlive app updates. When the size changes,
  each attached view is sent the screen again after `RESYNC_DELAY` (150 ms,
  for the program to redraw), and so is a view whose own size changed or
  that came back on screen: `Vt::view_snapshot` clears the view and its
  scrollback, writes the screen unwrapped for a wider view so rows map one
  to one (kept for the same width, zmx#303), top-aligns it in a taller view
  with the program's scroll region (or `1;rows`) so scrollback survives,
  and puts the cursor back. Width is not constrained: left/right margins
  (DECSLRM) lose ghostty's scrollback, so a shell line longer than the
  session width may redraw wrongly on the wider Mac while being edited;
  programs that wrap themselves (Claude Code) are fine. The app's pane says
  it through `ServerPaneLink.setShown` (`zc_stream_visibility`); `zetty-rs
  session attach` takes `ESC _ zetty-hidden ESC \` and `ESC _ zetty-shown
  ESC \` in its input, never passed to the program (bytes written before
  it starts wait in the pty, where a signal would end it), and with
  `ZETTY_MARK_SHARED` set prints `ESC _ zetty-shared ESC \` when the
  holder shares, for `RemoteServer` (remote-machines.md, "Server panes").
  A size is from 1x1 to `MAX_COLS`x`MAX_ROWS` (2000x1000,
  `session::check_size`): spawn, `Attach` and `Resize` refuse anything past
  it, since a peer's view sizes the session (security review, 2026-12-27:
  no upper bound let one view make the holder allocate without limit;
  `a_size_no_screen_could_show_is_refused`).
  Tested by `the_smallest_shown_view_sizes_the_session` and its neighbours
  in `holder.rs`, `an_attach_told_its_view_is_hidden_stops_sizing_the_session`
  and `aHiddenPaneStopsSizingTheSession`.
- **Nothing in a holder blocks.** Input waits in a queue (8 MiB; past it
  a client whose next frame is input waits, and is read no further once
  that frame is in, and query replies are dropped). Every other client is
  still read and answered, so Info, Capture and Kill reach a program that
  has stopped reading; a client that leaves with input waiting stays
  until it is queued. A client more than
  8 MiB behind on output is disconnected; a snapshot or capture it asked for
  does not count against that until sent (only its own bytes going out
  shrink that room, not older output queued ahead of it) (the snapshot goes out in 1 MiB
  frames, a capture too big for one frame is an error). A program that
  floods terminal queries and never reads the answers cannot hang it. The
  meta file is renamed into place without a flush to disk: a flush per
  resize stalled the loop. A terminal that hung up (the program closed its
  tty but runs on) leaves the poll set and its queued input is dropped:
  Linux reports POLLHUP whatever was asked for, and the holder spun at 100%
  CPU, also when input was still waiting to be written.
  zettyd serves at most 512 local connections at once (`MAX_LOCAL`; past
  it a new one is closed), and reads a frame as its bytes arrive, never
  allocating the length a header claims before they do.
  An accept that fails (out of descriptors) pauses accepting for 250 ms,
  in the holder and in zettyd: Linux keeps that connection queued and the
  socket readable, so retrying at once spins (macOS drops it).
- **Frames that arrived before a client went away still count**, whether the
  close shows as end of file or, on Linux, as ECONNRESET (a socket closed
  with a reply still unread in it). A holder keeps a client that closed only its
  sending side until every reply has gone out (a big capture takes more
  than one write). zettyd too: its connection reads on one
  task and answers on another that is never cut short by the client
  leaving, so every request read is answered (a client may close its
  sending side and wait) and an edit that started always finishes; one cut
  off midway left a running shell that no pane owned.
- **The terminal answers queries only while no client is attached**; an
  attached client's own terminal answers instead.
- **Kill** is SIGHUP to every process in the program's session (an
  interactive shell gives each job its own group), then SIGKILL to all of
  them 3 s later, or as soon as the program exits. When the program exits on
  its own the holder SIGHUPs what is left of its group only, tells clients
  `Exited`, and removes its two files.
- **Directories are private.** Server and holders directories are 0700 and
  the user's own; one others can write to is refused, one that is only
  readable is tightened. Connections from another uid are turned away, and
  the other way round: a client (`Conn::connect`, `to_holder`, so the app,
  `zetty-rs` and the supervisor) refuses a socket another user serves
  (`local::check_own_peer`), since anyone may have made `/tmp/zetty-<uid>`
  first and would read every keystroke (2026-12-19 security review).
- **A pane's variables never go on a command line.** `ps` shows every
  process's arguments to every user on the machine, and a project's own
  variables may hold a token, so zettyd passes a session's `env` to its
  holder in the holder's environment (`ZETTY_HOLDER_ENV`, a JSON list of
  pairs, open only to its owner), which the holder reads and removes before
  anything else; `--env K=V` stays only for an older zettyd starting a newer
  holder (2026-12-20 security review,
  `a_panes_environment_stays_off_the_holders_command_line`).
- **Socket paths must fit `sun_path`** (103 bytes macOS, 107 Linux), checked
  for a 64-character name before anything is created. That is why the
  runtime directory is `/tmp/zetty-<uid>` on macOS, not Application Support
  (which the spec keeps for saved state), and `$XDG_RUNTIME_DIR/zetty` on
  Linux. `ZETTY_SERVER_DIR` overrides it; tests use short dirs under `/tmp`.
- **No detach key.** Every byte, Ctrl+\ included, goes to the program
  (zmx's Ctrl+\ problem).
- **An attach puts the terminal back however it ends**: the session's
  end, stdin closing, or SIGTERM, SIGHUP, SIGINT or SIGQUIT from outside
  (raw mode sends Ctrl+C as a byte, so those come only from `kill`), and
  only once its output thread has stopped writing. Its handlers are put
  back before the wake pipe closes. Those exit 0; a connection that ends
  with no `Exited` (the holder killed, a server restart under a remote
  attach) says the connection was lost and exits 1.
- **`send --enter` is two writes**, the `\r` 50 ms after the text (the lesson
  in `agent-pane-refresh.md`).

## Workspace and recovery

- **State lives apart from sockets**: `~/Library/Application
  Support/Zetty/server` on macOS, `$XDG_STATE_HOME/zetty` on Linux
  (`workspace.json`, its `.bak`, `snapshots/`, `boot-id`). `ZETTY_STATE_DIR`
  overrides it; **a server with only `ZETTY_SERVER_DIR` set keeps its state
  in `$ZETTY_SERVER_DIR/state`**, so a test or development zettyd never loads
  the real workspace and starts its panes.
- **Durable writes** (`durable::write`): a fresh 0600 temp file, full flush
  (F_FULLFSYNC on macOS), the old file hard-linked to `.bak`, rename, flush
  the directory. The backup never fails the write: two writers of one
  file (the app's `zettyd serving` and zettyd) race to link it, so a link
  that finds another's is tried once more and then left. A newest file that will not parse (for the workspace,
  or fails `Workspace::validate`: a pane whose session is not its id's,
  an id used twice) falls back to `.bak`,
  and is moved aside as `.corrupt-<time>` first (`durable::set_aside`), so
  the next save does not make it the backup; two that do not parse are
  moved aside as `.corrupt-<time>` and the server
  starts empty, which ends no session, and keeps every snapshot. A copy set
  aside never takes the place of an earlier one: a second in the same
  second gets `-1` after its time (a link, not a rename;
  `two_files_set_aside_in_one_second_are_both_kept`, 2026-12-21). A file that
  cannot be read (permissions, a disk error) stops the server rather than
  being taken for corrupt, and a file from a newer format is refused before
  any fallback, even when this server cannot parse it.
- **Edits run one at a time** on a copy: the sessions an edit creates are
  started and the copy is saved before it becomes current, so a failed start
  or save changes nothing; `Edited` means it is on disk. Removed sessions end
  in the background, all at once (`sessions::end_many`), each written down
  first as `<holders>/ending/<name>@<pid>` until it is gone: a server
  stopped before it ended them (an update restarts it) ends the rest as it
  starts again, once the holders are scanned, only while that same holder
  runs under the name (`end_left_over`,
  `sessions_left_to_end_are_ended_after_a_restart`, 2026-12-20 bug sweep).
  A crash between an edit's starts and its save can still leave its new
  holders unowned (a window of milliseconds). `Subscribe` answers with the current state, then pushes
  every change in `seq` order (the latest state if a subscriber lags).
  Readers (`GetWorkspace`, `Subscribe`, checkpoints) read the last committed
  state and never wait for an edit, which can take seconds while a wake
  starts its holders.
- **A pane's session** is the server's `$SHELL -l` in the pane's folder
  (`$HOME` if that is gone) with `ZETTY_PANE=<pane id>`.
- **Checkpoints**: 60 s after start, then every 300 s, zettyd asks each awake
  pane's holder to `Checkpoint { path }`: the holder writes its screen and
  scrollback (text and styles, no modes) itself, skipping an unchanged
  screen (told by the length and hash of what it last wrote there, never by
  reading the file back in its loop; a file that has gone is written
  again); zettyd then flushes a file that was written to disk (the holder's
  loop must not wait on it). Stale temp files are swept each round, and
  snapshots of panes that are gone are removed.
- **Recovery only after a reboot** (the boot id differs from `boot-id`):
  each pane of an awake project whose session is gone is started with
  `--replay` of its snapshot, which the holder keeps (a second reboot
  before the next checkpoint replays it again). A holder that answers is
  never replaced, and a session gone without a reboot is not restarted (its
  program ended). Failing to read or save the boot id is logged and never
  stops the server from starting.
- **Panes that live elsewhere** (`Pane.elsewhere`: `Zmx { session, binary }`
  or `App`), from `Edit::ImportProject` (a project switched over from the
  app, its ids kept): the server keeps them in its tree but never starts,
  ends, probes, checkpoints, compacts or types into them, and never runs
  zmx; `busy` names them busy (`in zmx`, `in the app`) and `restart-agent`
  refuses with where they live. `Edit::MoveToServer` starts one here; a
  hibernate clears every mark (the app ends its zmx) so the wake starts
  them here; after a reboot (zmx gone too) recovery starts them and
  `Workspaces::bring_home` clears the marks before the server serves. A
  plain restart leaves them alone. `Edit::ReleaseProject` takes a project
  out for the app (`Applied::released`) and ends none of its sessions;
  importing it again adopts the sessions still running rather than
  restarting them. An id the workspace has already (project, tab, pane or
  session name) is `Exists`. A project brought in whole (a raw
  `import_project` or `replace_project` edit too) has at most
  `MAX_PANES_PER_PROJECT` (128) panes, as an import starts them all under
  the edit lock, and is checked as a saved workspace is: each pane's session is its own `p-<12 hex>`, and it
  carries no agent (the server records that from hooks only), and no tab
  nests splits deeper than `MAX_SPLIT_DEPTH` (32), else `Invalid`; a
  `Split` past that depth is refused too. Each split is two levels of the
  saved JSON and serde_json reads back only 128: deeper, the next start set
  the whole workspace aside (2026-12-20 bug sweep). A removed pane that lived elsewhere ends no
  holder, whatever runs under its name.
- **Switching a project** (7c, `switch.rs`, zetty-model `app_format`):
  `ImportProject { project, elsewhere, client }` takes one of the app's
  `workspace.json` projects (Swift's Codable shape: `{"leaf":{"_0":…}}`,
  `{"split":{…}}`, upper-case UUIDs) with its ids, a surface's UUID
  becoming its pane's id; every session's tabs become the project's tabs;
  cwd is `currentDirectory` else `workingDir` (beside one, `workingDir`
  is kept as `Pane::app_working_dir`, so export writes both back);
  `accountID` `@default` is
  no account (and export writes no account as `@default`, as the app
  stamps it) and `runningAccountID` is ignored. An `accountID` this server
  does not have is kept unchecked (unlike `NewTab`'s): it is the app's
  record of the pane, and the app starts its switched panes under that
  account itself; a pane this server starts on its own (after a reboot,
  at a wake) runs under the harness's default login while status still
  names the account, until the app's accounts reach the server. The app's `vertical`
  divider is `Dir::Horizontal`, and a split's ratio is an `f64` (the
  app's Double: an `f32` lost digits past the seventh). `elsewhere` maps a surface id to
  `{"kind":"zmx","session","binary"}` or `{"kind":"app"}` (a pane named
  that is not in the project is `NotFound`); `client` owns the panes of a
  project that does not preserve its sessions. `ExportProject { project,
  release }` answers `Exported` in the app's format (one session titled
  with the project's name; only what the server holds, so the app merges
  its own view state back), and with `release` takes it out.
  `ReplaceProject` (same fields as `ImportProject`, 7j) swaps a switched
  project's layout in place and starts or ends no session: the app keeps
  editing its own copy and sends it after each save, opening and closing
  its server panes itself. The CLI's
  `--zmx BINARY` marks every pane as the app's zmx session
  `zetty-<first 8 hex>`. The fixture both sides read is
  `Tests/ZettyCoreTests/Fixtures/app-format/project.json`
  (`ServerAppFormatTests.swift` decodes it with the app's types), and
  `exported.json` beside it is what export writes for it
  (`the_exported_fixture_is_what_export_writes` fails when export changes;
  `ZETTY_WRITE_FIXTURES=1` writes it again), which the app's types decode
  too (`serverExportDecodesAsAProject`).
- **Replays keep text and colours only** (`replay::text_and_colours`), so a
  saved screen cannot leave the alternate screen, mouse reporting or a title
  set in the new session. A dim `── restored ──` line follows it.
- **Client-owned panes** (`Owner::Client(token)`) end, one `ClosePane` each,
  once no connection has sent `Claim { token }` for 30 s; at start-up every
  owning token gets that grace to come back, and so does a token that owns
  panes and was never claimed (`owners::watch`, on every workspace
  change). A claim during the closing
  stops it: `Claimed` waits for the close in progress, and no pane of the
  token closes after it.
- **Test hooks**: `ZETTY_BOOT_ID` (act out a reboot by changing it; it is
  added to the system's boot id, never put in its place, so one left set
  cannot hide a real reboot),
  `ZETTY_CHECKPOINT_SECS`, `ZETTY_OWNER_GRACE_SECS`, `ZETTY_PROBE_SECS`. Never set them for a
  real server.
- **Known limits**: OSC 133 prompt marks are not in a reattach snapshot
  (Ghostty's formatter has no extra for them; live output keeps them).

## Permissions (7h)

- **The grants live on the holder identity** (`zetty-holder`,
  `co.webteractive.zetty.session`): a session's programs are charged to their
  holder (spawned disclaimed), so Full Disk Access, Accessibility and Screen
  Recording given to it reach every pane. Only a process judged as the
  holder reads its status, and only the identity that asks gets a prompt, so
  `zetty-holder --permissions` / `--request KIND` (`grants.rs`) do it, started
  by zettyd exactly as a session's holder (`spawn::spawn_disclaimed`) for
  `GetPermissions` / `RequestPermission` (`permissions.rs`). Only the
  holder's own flags pick a mode: not the command after `--`, nor a
  flag's value (a session named `--permissions`). `RequestPermission`
  is refused unless the caller is local (the relay and tailnet peers get
  Refused, as `AttachApp` does): a prompt shows on this Mac's screen.
- **Reading never prompts**: `AXIsProcessTrusted`,
  `CGPreflightScreenCaptureAccess`, and Full Disk Access by opening the
  user's `TCC.db` read-only (opened granted, EPERM/EACCES missing, anything
  else unknown; no byte is read). Asking: the Accessibility and Screen
  Recording prompts; Full Disk Access has none, so Settings opens its pane and
  reveals `Contents/Helpers/zetty-holder` to drag in.
- **Settings** (`HolderGrantsView`, under the server switch, only while
  `zetty-server` is on): a row per grant with its status, read off main with
  a 3 s timeout when Settings shows, when the app comes back to the front,
  and every second for 15 s after a button or the switch, but only while
  Settings is open on Sessions (`NSView.isOnScreen`: its window outlives
  closing, so without it each Cmd-Tab started a holder); a server that does
  not answer shows every row as unknown ("not running or not answering"), one
  that answers with an error shows its words (`ServerPermissions.Unreachable`
  vs `ServerError`), never an alert. macOS prompts once per identity, so a
  grant asked for that stays missing turns its button into Open Settings…
  (`HolderGrant.action`). Tests never ask for
  a real grant: it would prompt on the machine running them.
- A copy of the app elsewhere (the isolated test app) has its own holder
  path, so macOS may list it separately.

## Agents

- **The board** (`zetty_model::agents`) is the old Swift `AgentStatusBoard`'s
  rules (`agent-detection.md`), ported rule for rule and now the only copy (`AgentBoard::apply`,
  `observe_foreground`; the Swift tests have Rust twins): newest report
  wins and a tie goes to the later source (hook < terminal < mod), a report
  never counts as newer than its arrival, a prompt waits until every loop
  that asked moves on, misses reset only on presence, and an end clears the
  pane (`GetAgents` leaves it out; the push says `ended`). zettyd adds one
  rule of its own, having no replay: a running or waiting status no report
  has confirmed for 15 minutes ages to idle on the first miss
  (`age_stale_on_miss`). It is kept for the next start
  (`<state>/agents.json`, each pane's deciding report, written when what
  shows changes, `Agents::kept_in`) and replayed when zettyd starts, as
  the app replays its event log: in memory only, a restart (an update, a
  `zetty migrate`) forgot every agent until it ran a hook again, so `zetty
  hibernate` called each quiet Claude busy (2026-12-30,
  `a_restarted_server_still_knows_an_idle_claude`). Not after a reboot:
  those panes are new sessions being resumed
  (`a_server_started_after_a_reboot_replays_nothing`). Statuses are pushed
  (`AgentStatus`) only when what shows changes, and `GetAgents` answers
  them all. A question or a finished turn the board reports
  (`ApplyResult.raised_attention` / `finished`) is pushed as
  `AgentAttention { pane, raised, finished }`, for the app's notification
  and banner.
- **Handoff states are pushed too**: after each `WorkspaceChanged` and
  whenever a hibernation starts, is called off, fails or a waiting handoff
  is deleted (`Hibernations::touched`), a subscriber gets
  `Handoffs { panes }`, every pane's `writing`/`failed`/`ready` by full
  id, only when it changed (none while no pane has one). A pane that finishes writing while others
  still write is seen at the next of those. The app hears all of it
  through `ServerAgentFeed` (ZettyServer: statuses, attention, jobs, and
  each project's `hibernated`, panes and handoffs; it subscribes again
  every 2 s while the server is away, and reads `GetAgents` once after each
  subscribe, since pushes carry changes only and a relaunched app would
  otherwise show no dot until the next one; a status already pushed newer
  is kept). The app has no other source for a Server Project's server
  pane's agent (a server pane of a project not switched is on the app's
  own board, `ServerProjectScope.zettydHolds`): the
  app's own hook is quiet there and zettyd reads no titles or OSC 9;4, so
  without `zettyd setup`'s hooks the dot rests on what the app forwards
  (`agent-detection.md`). `OwnHibernation` (local only) tells
  zettyd the app has handed hibernation over: from then `ReplaceProject`
  keeps zettyd's own `hibernated` flag instead of the app's.
- **Presence comes from the pty**: zettyd's probe reads what is in front
  through `HolderPane::foreground` (the core's `front_from_holder`; a
  nested shell is the shell, an unreadable front is no reading at all;
  the session's own group is the shell only when its name is a shell's or
  unknown, so `exec claude` or a pane command that is not a shell reads
  as that program).
  Restart still reads `agents::front` (until the core's restart takes
  over): the shell, a
  program, or **unknown** (no group: never read as either, so a failed read
  or an older holder never ends an agent or gets typed into). The name
  (`foreground`) only names it, from the leader's argv by the app's
  `toolName` rule (a native Claude's process is named after its version;
  an interpreter's tool is its script). zettyd asks every 2 s for each
  awake pane with a live agent; two answers with the shell in front end
  the agent and outrank every earlier report.
- **A holder says when a person typed**: `Info.last_input_unix_ms` is the
  last input from an **attached** view (Unix ms), never from a one-shot
  connection (`zc_send`, zettyd's own sends), so an agent typing into a
  pane does not count as use. An older holder leaves it out (`None`).
  Nor does a write that is only the terminal's own (`only_terminal_replies`):
  focus reports (`ESC [ I` / `ESC [ O`), answers to a program's queries,
  and SGR mouse reports of the pointer moving or the wheel
  (`pointer_only`: Claude tracks any motion, `?1003h`, so the pointer
  crossing a pane, or the hibernate banner rebuilding the view under it,
  sends `ESC [ < 35;…M`). Stamped, each called off a hibernate started
  from the window about a second in, after `/compact` was typed (focus and
  replies 2026-12-29, pointer 2026-12-30: "hibernate stops after the
  compacting"). A key or a click still counts. A holder keeps the filter
  it started with: a pane started before the fix gets it once its
  session is restarted (a hibernate and wake, or a new pane).
  `HolderPane::detached_work` reads `ps` on the holder's machine once
  (`ProcessTable::read`): a child of the program in front with no terminal
  (`??` on macOS, `?` on Linux). A holder or `ps` it cannot read counts as
  work (fail closed): kept awake and asked about, never counted idle.
- **What resume needs is saved, once**: when a pane's agent first names its
  conversation (or it changes) the workspace keeps `Pane.agent` (harness,
  id, folder, login) through `Edit::SetAgent`, which is the server's
  alone: `Msg::Edit` refuses it from any client (`Refused`), and
  `AgentReport` is refused from a tailnet peer or a relayed connection,
  since a pane's hooks report on its own machine (2026-12-20 bug sweep;
  `a_peer_cannot_report_a_panes_agent`). No save per hook. An end
  clears it only once the probe sees the shell back in front twice: a
  shutdown's SIGTERM runs Claude's SessionEnd hook too, and that
  conversation must still resume (final review, 2026-12-19).
- **Hooks**: `zetty-rs hook <harness> <state>` reports for `$ZETTY_PANE`
  (zettyd sets it in every pane) to the server named by the pane's
  `ZETTY_SERVER_DIR`, which `pane_spec` does not set: a pane inherits
  zettyd's own through its holder (or neither has one and both use the
  default), the same server either way. It never fails or prints: no pane, no
  server or a bad payload is silence within a second. Server panes do not
  set `ZETTY=1`, so the app's own hook stays quiet in them. `zetty-rs hooks
  install` merges the Claude Code hook groups into `settings.json`
  (`--claude-dir`, else `$CLAUDE_CONFIG_DIR`, else `~/.claude`), keeping
  everything else; entries are ours by program name (`zetty-rs`/`zetty`)
  plus `hook claude`, wherever the binary lives. A reinstall replaces our
  command and matcher in our group and keeps a command the user added to
  it; an event whose value is not a list leaves the file alone (an error).
  Install and `zettyd setup` warn on stderr when the `zetty-rs` they would
  name sits in a cargo build folder (an ancestor with `CACHEDIR.TAG`):
  `cargo clean` would break every hook. `settings.json` is replaced
  through a temp file keeping its mode, nothing left beside it (never
  `durable::write`'s 0600 and `.bak`); one that is a link (dotfiles) stays
  one: its target is replaced in place. `uninstall`
  rewrites only a file it took one of ours out of: anyone else's is left
  byte for byte (no reformat, 0600 or `.bak`). The file logic is
  `zettyd::claude_hooks`, shared with `zettyd setup`.
- **`zettyd setup [--off]`** (`zettyd::setup`, rules in
  `zetty_model::setup`) installs, for the server's panes: the Claude hooks
  in `~/.claude` and each Claude account's folder; Codex's `notify` in
  `~/.codex` and each Codex account's `config.toml`, as
  `zetty-rs hook codex <the old notify…>` (the app's chaining, so the
  user's or the app's own notify still runs after ours). The whole array is
  read, across lines and with comments (`notify_level` is another key);
  ours is found anywhere in it (the app may wrap it) and moved to the front,
  never stacked, and `--off` takes just ours out of the chain, so no backup
  file is kept. A `notify` it cannot read is left alone and reported; and
  the mod, copied from `$ZETTY_MOD_DIR` or `<bin>/../share/zetty/mods/` to
  `~/.zetty/mods/zetty-bridge` (the app's folder too) when the versions
  differ, the app's copy rules. Folders that do not exist are skipped.
  `<state>/setup-on` marks it on and names the home it was applied to:
  `serve` repeats it at start for that home (`Setup::as_marked`), not its
  own `HOME`, and `--off` undoes that home's; an older empty marker falls
  back to `HOME`. (A test copy's LaunchAgent runs with the account's
  `HOME`: before the marker named its home, it wrote its `/tmp` hooks into
  the real `~/.claude` and `~/.codex`, 2026-12-29.) While it is on,
  `pane_env` (read at each pane start) gives panes `ZETTY_BIN` and the mod
  in `CLAUDE_CODE_PLUGIN_DIRS`. `--off` takes it all out, the mod's copy and
  its plugin-folder entries too, unless the app is set up here (its
  `~/.zetty/hooks/zetty-hook.py` exists): the app uses the same folder and
  entry, and a Claude it started would lose its module. The app runs it
  (`ServerServiceRunner.apply`, `ServerService.setupArguments`) while
  `zetty-server` is on, before it installs or restarts the service, and
  `--off` once it is off, only where the service was ever touched; a Mac
  that never ran the server gets nothing written. (Glen, 2026-12-29: the
  panes zettyd starts set up the hooks and carry the project's env; before,
  nothing installed it unasked, and a Server Project woken by zettyd had no
  status dots and was never kept awake by a running agent.)
- **`zetty-rs hook codex <chain…> <json>`**: Codex passes its JSON last;
  the hook reports idle with `thread-id` as the session, then execs the
  chain with the JSON, as the app's hook script does. Writes to a user's
  config never use `durable::write` (it leaves a `.bak` and sets 0600).
- **Resume lines** (`claude --resume '<id>'`, `codex resume '<id>'`, after
  `cd '<folder>' &&`) are made only when every part is typeable and has no
  backslash: inside fish's single quotes `\'` is an escape, so POSIX quoting
  would not hold. Nothing is dropped to make one (a resume in another folder
  or login finds no conversation): no line instead. Every typed resume or
  start line goes after Ctrl-U (`recovery::CLEAR_LINE`), so a half-typed
  shell line is cleared rather than run with it.
- **Resume after a reboot**: a rebuilt pane with a saved conversation gets
  its resume line once the shell has drawn (the screen changed from the
  replayed one, then held still; 4 s at most), and only while the shell is
  in front (10 s at most): a startup program such as an update prompt
  would read the line itself. A pane left as a plain shell is logged with
  why. It runs under the login the hook last reported (`""` unsets the
  variable, whatever zettyd's own environment holds), else the pane's
  account.
- **Restart in place** (`RestartAgent { pane, force, keep_input }`) is
  the agent core's (`zetty-agent-core::restart`, host in
  `zettyd/src/pane_handoff.rs`), as the app's ⟳ is. The pane's front
  decides the harness: a Claude or Codex in front is it; the shell means
  the agent already left and the one the pane kept is resumed; any other
  program is refused (`Unsupported`), and a front that cannot be read is
  refused too. No conversation kept is `Unsupported`; one restart or
  handoff per pane at a time (`Exists`). Declined (`Refused`, the app's
  `agentMidTurn` words) only while the board says `running`, unless
  `force`: a question waiting is caught on the screen, not by the status.
  Answered `Restarted` as soon as it has started (R1); the job runs on a
  thread of its own and its start and end are pushed to subscribers as
  `AgentJob { pane, job, phase, finish, message }` (`finish` is the core's
  `Finish` in snake case: `back`, `did_not_quit`, `kept_input`, …). With
  `keep_input` (the default; the CLI sends `!force`) a draft or question in
  the box ends it as `kept_input` before anything is sent. SIGTERM to
  Claude's own process, or `/quit` typed into a Codex composer cleared
  first; 30 s for the agent to go and 60 s for the new one to draw its
  input, the app's budgets (the zettyd tests' fake agents draw a box and a
  `›` composer for this). An agent that does not quit is left as it was
  and nothing is typed. The logins it may run under are the app's
  (`~/Library/Application Support/zetty/agent-accounts.json`), else
  zettyd's `accounts.json`.
- **Pane handoff** (`Handoff { pane, to, asking, force, cancel,
  brief_only }`, `zetty-rs handoff`): the core's
  `pane_handoff::Handoffs`, needing no app. Its agent is asked to write
  `~/.zetty/transfers/<pane>.md` (typed into its box, never over a draft;
  with `asking` nothing is typed and the prompt comes back as
  `HandoffAsked`), and once the brief is there and the hooks report the
  agent at rest it quits and a session under `to` starts on the brief, as
  a restart does (pushed as `AgentJob` with `job: handoff`).
  `brief_only` leaves the shell and the brief (`zetty move`). `cancel`
  calls off one still waiting on its brief (`HandoffCancelled`, else
  `NotFound`); an unknown `to` is `NotFound`, naming the choices. Hook
  reports reach the waiting job through `pane_handoff::observe`. A job
  waiting when zettyd stops is not resumed: its agent keeps running and a
  new handoff can start; briefs over a day old go at zettyd's start.
- **The app asks zettyd for a Server Project's server pane's restart and
  handoff**, its agent reports and its busy read
  (`ServerProjectScope.zettydHolds` / `busySplit`): zettyd's workspace
  holds only those. A pane Server Panes started in a project not switched
  is a bare session there (zettyd answers "no pane" and skips it in
  `Busy`, which would read a working agent as idle), so the app's own core
  runs its jobs, board and busy read, reaching it through `ZmxRunner`'s
  server route; the busy read's core part is read with no zmx installed
  too (2026-12-30: ⟳ on Home with Server Panes on said "no pane …"). It
  shows its `AgentJob` pushes (`ServerAgentFeed.Update.job` →
  `agentJobStarted` / `agentJobFinished`): the same cover, flash and sheet
  as a zmx pane's, whose jobs run in the app's own copy of the core
  (`agent-pane-refresh.md`, `agent-handoff.md`). It covers a pane before a
  request it sends and lifts a cover no finish reached after 150 s. The
  hook reports it forwards (`reportToServer`, the mod's turn readings
  included) reach `pane_handoff::observe`, so a brief is deleted after the
  new session's first turn with no zettyd hooks installed.
- **Hibernate and wake run on the agent core** (`hibernate.rs` and
  `wake.rs` drive `zetty_agent_core::{hibernate, wake}`; the app's
  behavior is `hibernation-handoffs.md`). Since agent-core Task 24 the app
  drives the same core through the bridge for its own projects, server
  panes included (the core's `ZmxPaneHost` routes a server-registered
  session's `send`, `historyVT` and pids through `ZmxRunner.servers`), so
  both sides share one implementation; what follows is zettyd's own path. The CLI's busy check comes first
  (an agent in front counts as busy; `--self`'s pane does not).
  `Hibernate { project, handoff, own }` refuses Home ("Home can't be
  hibernated", the app's words; zettyd holds no window, so "the only
  project" is not refused) and answers at once with `Hibernating
  { compacting, own }`. A record is taken only for a pane whose front is
  Claude or Codex (`facts_of(.., false)`: a report alone does not count),
  titled by its tab until the conversation's own title is read;
  `compact::handoff` sorts each into nothing said (left out), compacted
  already (recorded, nothing typed) or to compact. The core's
  `HibernationRun` (one per project, `Compactor::with_timing`) types the
  compaction only into an empty box and waits for the marker; a cancel
  stops it before the next key (B3), and a compaction still running from
  a called-off attempt is waited on by the next one (B4, no refusal). The
  asking pane (`own`, `--self`) answers `compact` or, with nothing to
  compact, `none` (B5); it is never read or typed into, and the run starts
  0.5 s after the reply. `CancelHibernate`, `Wake`, a pane added or closed,
  and a person typing in any of its panes (holder `last_input_unix_ms`
  newer than the run's start, read each second; B12) call it off. All
  compacted: `save_put_away` files the compacted panes' records in
  `<state>/handoffs/<pane>.json` (`RecordStore`: 0600 in a 0700 folder,
  written whole) and leaves every other record alone, a handoff waiting to
  be picked among them (B8); then each Codex is told `/stop`
  (`stop_codex_terminals`: ending a session does not reach what its
  daemon runs), each shell at its prompt is typed `exit` and given
  `TEARDOWN_GRACE` (3 s), and only then `SetHibernated` ends what is left
  (B14). One failure leaves the project awake and `kept_awake` (B11), the
  pane's status `handoff: failed`; `writing` while preparing, `ready` for a
  hibernated pane with a record. Nothing is written before the put-away,
  so a server restarted mid-preparation leaves the project awake. No work
  (no agents, `--no-handoff`, nothing to hand off) puts the project away
  before the answer. The record has the app's shape (`surface, agent,
  sessionID, cwd, accountID, requestedAt` in the 2001 epoch, `project,
  title, wake`) plus `config`; zettyd's older `{pane, project, agent{…},
  requested_at}` records still load. `ZETTY_HANDOFF_TIMING=test` shortens
  the timings for tests (debug builds only).
  **`Wake { project, mode }`**: a pane wakes its agent only from its
  record (W1; a pane without one wakes as a shell). `resume` types the
  resume line plus `WAKE_LINE` (afresh if the conversation is gone), `fresh`
  the harness alone, `shell` spends the records and starts nothing. The
  line is typed only into a shell, once it is in front and holds still
  (`type_wake_line` waits up to `SHELL_WITHIN`, 10 s, and types nothing
  into an agent, an editor or a front it cannot read: fail closed), and
  the record stays, marked with the choice (`apply_wake`), until the agent
  is back: its first hook report (`wake::observe`) or 60 s after the line
  went, whatever is in front then (kept longer, a later start would type
  it again into a shell in use). A zettyd stopped before the line went
  types it at its next start (`retype_at_start`; W3). A line not typed
  never stays marked (`record_after`, final review 2026-12-29): an agent
  already in front is back, so its record is spent; no shell in front
  within `SHELL_WITHIN` puts the record back to waiting (`unmark`), so no
  later start types it into a shell in use. `Wake` first drops the board's record of each pane
  (`Agents::forget`), so a shell slow to start is not read as the agent's
  end. One wake of a project at a time (`wake::Wakes`): a second waits,
  finds it awake and answers `Woke { agents: 0 }`.
  **`WakePane { project, pane, start }`** (W2) wakes the project as that
  one pane, the others closed: `handoff:<pane>` (its whole id or a unique
  prefix of 8 or more) resumes that waiting handoff (re-filed under the
  kept pane and marked once the project is back, spent as above, so a
  failed edit or a stop loses nothing),
  `fresh:<claude|codex>` starts a harness, `shell` nothing; the handoffs
  not picked keep waiting (one filed under the kept pane's id is re-filed
  under a new id). `DeleteHandoff { pane }` throws a waiting one away
  (`Edited`). `GetHandoffs { project }` → `HandoffList { records }`: every
  record of the project in the core's wire shape (titles, agents, ages),
  for the app's chooser and placeholder. `TakeHandoff { pane, account? }`
  → `HandoffLine { line?, resuming }`: a handoff waiting on an awake
  project, started in a new pane (the chooser): the line planned as the
  core's `PlanWake` plans it on `account`'s login, and the record spent;
  zettyd types nothing (the new pane is the app's to start).
- **Settings and hibernate-after** (`settings.rs`, `project_settings.rs`,
  `auto_hibernate.rs`). zettyd reads `hibernate-after`,
  `zetty-hibernate-handoffs` and `preserve-sessions` from the user's config
  file itself (zetty-config's `ConfigService`: `ZETTY_CONFIG_FILE`, else
  `$XDG_CONFIG_HOME/zetty/config`, else `~/.config/zetty/config`), watched
  every second; it never writes or makes that file (no file: every
  default). `GetSettings` → `Settings { values, app, from_file }`.
  `SetSettings` is retired: the previous release's apps still send it at
  attach, answered `Edited`, changing nothing; the old
  `<state>/settings.json` is left unread. A project's env and
  `autoHibernate` come from the app's `project-settings.json`
  (`ZETTY_APP_SUPPORT_DIR` or the app's support folder; Home under
  `@home`, any other by `canonical_key(root)`), looked at on every lookup;
  with no entry, what the app sent with the project counts. With no app
  running, `zetty-rs config` edits the file through the app's editors
  (`local_config.rs`); it goes to the app while the app is attached, and
  is refused while the app runs unattached. Handoffs need both booleans
  (default on).
  `AppUse { on_screen, used }` (this machine's app, or a peer's view of
  this server; refused relayed) stamps those projects used now; each
  connection's `on_screen` replaces what it said before and goes when it
  ends; an automatic hibernate of a project shown or used again is
  cancelled (B12). The timer (`auto_hibernate::run`) passes every
  `PASS_EVERY` (`ZETTY_AUTO_HIBERNATE_TICK_SECS` for tests, debug builds
  only) while `hibernate-after` > 0, over projects whose every pane is a
  server pane (one with panes elsewhere is the app's to hibernate). Use is
  the latest of the workspace's `last_used_at` (the app's), an `AppUse`,
  and a person typing into a pane (the holders' `last_input_unix_ms`;
  typing also ends `kept_awake`); a project seen for the first time gets a
  whole window. The core's `AutoPass::candidates` picks the idle ones;
  each pane is then read (`PaneRest`: front, hook state, detached work,
  the box only when `needs_prompt_box`, transcript date) and
  `should_hibernate` decides; Home, a project on screen, kept awake, with
  its own `auto_hibernate = false`, or the only project never goes (once
  the app has handed over, its Home counts beside zettyd's projects even
  when Home is not one of them, so a lone Server Project is timed). It
  hibernates with `HibernateKind::Automatic` (a conversation quiet for
  over a week leaves no handoff).
- **The app hands a Server Project's hibernation over**
  (`TerminalViewController+ServerHibernation.swift`, `ServerHibernation`
  in `ZettyServer`). With `zetty-server` on, `AppDelegate` sends
  `OwnHibernation` (first `SetSettings` with its `hibernate-after`,
  `zetty-hibernate-handoffs` and `preserve-sessions`, but only to a zettyd
  whose `GetSettings` lacks `from_file`: the previous release's, which
  does not read the file), again at each config change
  and each minute's pass (a restarted zettyd has forgotten both), and only
  then sets `serverOwnsHibernation`; until then the app's core runs it.
  zettyd keeps the handover across restarts (`<state>/hibernation-handed-over`),
  so a `ReplaceProject` sent before the app repeats it cannot wake what
  zettyd put away. At each `OwnHibernation` zettyd moves in the app's
  handoff records for panes it holds (`~/.zetty/handoffs/<UUID>.json` →
  its store under its ids, `hibernate::import_app_records`; never over one
  it has), so a project the app hibernated before the handover wakes
  from them. A record whose conversation its pane's agent is already
  running, in an awake project, is spent (a wake left the file behind)
  and dropped instead, from the app's folder and from zettyd's own store;
  brought in, it showed `handoff: ready` on an awake project and could
  have woken it from that old brief (library, 2026-12-30,
  `a_handoff_the_pane_already_resumed_is_dropped_at_the_handover`). A
  waiting record for another conversation stays (the chooser offers it).
  From then a Server Project's hibernate, cancel, wake, one-pane wake,
  handoff list and delete are zettyd's (`Hibernate`, `CancelHibernate`,
  `Wake`, `WakePane`, `GetHandoffs`, `DeleteHandoff`, `TakeHandoff`); the app's own
  `hibernate-after` pass skips them (`ServerProjectScope.appTimed`) and
  reports use instead (`ServerUseReporter`: `AppUse` on a held connection,
  the shown panes and those typed into, at most every 5 s while typing,
  at once on a project switch, and at each minute's pass). The project's
  `auto-hibernate` override goes with its copy (`autoHibernate`,
  `ServerProjectScope.payload`; `AppProject.auto_hibernate`), and so does
  its environment (`env`, the resolved Project Settings → Environment;
  `Project.env`): `pane_spec` gives it to every pane zettyd starts itself
  (a wake, a reboot's rebuild, a moved-in project), after `ZETTY_PANE` and
  before the pane's account, which wins a clash as in the app; a project's
  own `CLAUDE_CODE_PLUGIN_DIRS` gets the mod put back beside it
  (`setup::pane_env`). The values sit in zettyd's `workspace.json` (0600,
  in a 0700 folder), as private as the app's store, and never leave it: the
  view clients get (`GetWorkspace`, `WorkspaceChanged`, built in
  `workspace::change`) drops each project's `env`, an edit's reply
  (`workspace::applied_for_clients`, a raw `release_project`'s `released`
  included) clears it, and `ExportProject` (`app_format::export`) sends
  none back (commit security reviews, 2026-12-29). A new reply carrying a
  `Project` goes through one of these. A change to it is sent again (the payload's `data` differs). The app
  mirrors the feed: a run it asked for is followed by its panes' handoff
  words (`ServerHibernationRun`: nothing writing is read again 3 s later,
  since the words turn `ready` just before the hibernated flag lands), a
  project zettyd put away is put away here without ending sessions again,
  and one zettyd woke (the app quit, or `zetty-rs wake`) is opened here.
  While such a project is hibernated its server panes are not marked the
  app's (`ServerPanes.elsewhere`'s `wokenByServer`): zettyd's wake starts
  them and types each agent's line. Those panes get zettyd's environment
  and the project's own (`Project.env`), not the app's per-pane variables
  (`ZETTY_SURFACE`), so the app's hook is quiet in them, as in every pane
  zettyd starts; their agents reach zettyd's board through `zettyd
  setup`'s hooks (`ZETTY_BIN`), on while `zetty-server` is, or what the
  app forwards.
- **Home is a Server Project like any other** once switched (Project
  Settings, or `zetty migrate`): its copy carries `isHome` (`AppProject.is_home`),
  so zettyd never hibernates it, and zettyd's "the only project never goes"
  then always has Home beside any other Server Project.
- **The app's scratch panes run on the server** while `zetty-server` is on:
  the app asks zettyd for `Scratch { owner: <this run's token> }`
  (`ServerScratch.make`, off main: the CLI's `scratch` on the control
  socket's queue, ⌃⌘N on a background queue) and adds the scratch project
  with zettyd's project and pane ids, its pane a server pane
  (`WorkspaceModel.addScratchProject(onServer:)`), so the pane attaches to
  the session zettyd started. The token (`ServerAppLinkRunner.owner`, new
  each launch) is claimed on the app link (`zc_app_link_open_owner` sends
  `Claim` before `AttachApp`), so the pane ends `owners::GRACE` (30 s) after
  the app quits or crashes. Only while the link is attached: zettyd expires
  an owner no connection claims, which would end the pane under the app.
  Otherwise, a refusal, or an account sign-in pane (it needs the account's
  environment): the app's own scratch, as with the server off. zettyd
  starts it with its own environment, not the app's.
- **Server panes need no zmx.** The foreground poll, the hibernation and
  CLI busy reads, the handoff consume backstop and the Sessions view's
  interrupt read server panes' pids from their holders
  (`ZmxRunner.sessionPIDs(zmxPath: nil)` gives the server's alone), so
  `ZETTY_TEST_NO_ZMX=1` or a missing zmx only loses the zmx part.
- **Scratch panes** (`scratch.rs`; the core's `scratch::next_name` and
  `IDLE_DETACHED`). `Scratch { owner }` → `ScratchMade { project, pane }`
  adds a project with `scratch: true` (`Edit::NewScratch`), named as the
  app names them ("scratch", "scratch 2", …), rooted at the user's home,
  one pane. With `owner` (an app's `Claim` token) the pane is
  `Owner::Client` and ends `owners::GRACE` after that client is gone;
  without, it is the server's and ends at `ScratchClear` or once it has
  sat `IDLE_DETACHED` (30 min; `ZETTY_SCRATCH_IDLE_SECS` for tests, debug
  builds only) with no view attached (the holder's `Info.attached_views`;
  an older holder that leaves it out is never idle) and its shell in
  front. A scratch project goes with its last pane (`ClosePane`,
  `CloseTab`), is never rebuilt after a reboot, and at start one none of
  whose sessions runs is dropped (`drop_dead_scratch`). `ScratchClear {
  force }` asks `busy` for every scratch pane and refuses with the core's
  `busy::refusal` unless `force`. The hibernate-after pass skips scratch
  projects.
- **`zetty-rs run ACCOUNT`** execs the account's harness on this machine
  with its config folder set; it refuses `--server`.
- **Accounts are per server** (`accounts.json` in the state directory):
  a harness's named login, which is its config folder. A pane's sessions
  start with `CLAUDE_CONFIG_DIR`/`CODEX_HOME` set to its account's folder;
  `NewTab` can name one, a split keeps its pane's, `SetAccount` applies
  from the pane's next start, `Split` can name one (none keeps the split
  pane's). An account a pane uses cannot be removed. A pane with no
  account runs under the harness's default login: holders are never handed
  zettyd's own `CLAUDE_CONFIG_DIR`/`CODEX_HOME` (`spawn.rs`), which a
  zettyd started from an account's pane would otherwise pass to every pane.
- **Tests never run a real harness**: they set `SHELL` to a script that
  puts fake `claude` and `codex` (perl scripts, so they read as the
  harness) first on `PATH` and runs `sh -i` without login profiles
  (macOS's `path_helper` would put system folders first); an `ENV` rc
  stands in for slow startup files. `FakeHolder` stands in for an older
  holder. The handoff tests use `zettyd/tests/fixtures/fake-claude.pl`
  (shared with zetty-cli's), which draws Claude's box and, asked to
  `/compact`, writes the marker, keeps a draft, or compacts forever, in a
  temp `HOME`; asked to write a handoff brief it writes one (not with
  `FAKE_MODE=nobrief`). The plain fakes draw their input too (a box after
  Claude's args line, Codex's `›`), as a restart waits for it; the one
  that ignores SIGTERM sleeps past the 30 s quit budget. A test that
  starts zettyd again keeps the old `Server` handle until it ends:
  dropping it ends the holders in its folder. Compaction itself is tested on a scripted `Pane`. `ZETTY_PROBE_SECS` speeds up the probe.
  A test that runs a script the moment it writes it, while other tests
  spawn, writes it from a child process (`write_program` in
  zetty-client's `ssh.rs`): written by the test process, a child forked
  meanwhile holds it open until its exec, and Linux then refuses to run
  it with ETXTBSY (2026-12-20).

## Moves (`zetty move`)

The flow, Glen's git rule and the app's side are in `project-move.md`; the
server's messages:

| Message | From | Answer |
| --- | --- | --- |
| `MovePlan { root, peer }` | this machine's own clients | `MovePlanned { plan }`: `mode` (`full`, `git`, `sync`), the target `path`, `files`, `bytes`, `skipped`, `free`, or `refusal` for every failure (dial failures included), changing nothing |
| `MoveSend { id, root, peer, manifest }` | this machine's own clients | takes the connection: `MoveProgress { sent, total, files }`…, then `MoveSent { path, summary }` or `Error` ("no answer from <peer> after the files were sent" is the uncertain case) |
| `MoveIn { id, rel_or_abs, mode, source }` | a tailnet peer's zettyd (port 47392, as `Dial`) | takes the connection for `moves/receive.rs`: `MoveProbe`, `MoveEntries`/`MoveNeed` (chunks of 5000 paths), `MoveFile` + its bytes as `Input` frames (≤ 1 MiB) or `MoveBundle`, `MoveLand`, answered `MoveLanded { path, summary }` or `Error` |
| `GetMove { id }` | this machine's own clients | `MoveInfo { path, manifest }`, each agent with the `brief_path` written here, or `NotFound` |

- **`zc_next`** (C ABI) and `ServerConnection.next()` read the messages
  after a request answered in several (`MoveSend`'s progress); `zc_set_timeout`
  bounds each wait, and the app counts 60 s of silence as a dropped move.
- `MovePlan`, `MoveSend` and `GetMove` from a relay or a peer are refused;
  `MoveIn` only from a tailnet peer. A move id is a file name (letters,
  digits, `-`, `_`, ≤ 64).

## Clones

The app's clones (`project-clones.md`) on the server's machine:
`zetty_model::clone` is `CloneSupport` (plan, names, slug, the home and
delete guards, `cp` noise), `zettyd/src/clone.rs` is `CloneRunner`, and
`Project.clone_source` is the app's `cloneSource` (`cloneOf` in status).

- **The clones folder is `$ZETTY_CLONES_DIR`, else `~/.zetty/clones`**,
  made absolute from zettyd's folder and without `.` or `..` (a relative
  one made clones the delete guard then refused); tests always set it. Nothing outside it is ever deleted
  (`is_safe_to_delete`, `..` and relative paths refused), whatever a
  project's `clone_source` says.
- **Copy:** `cp -Rc` on macOS, `cp -R --reflink=auto` on Linux, then
  `cp -R`; only socket and fifo noise is tolerated. A root reaches `cp`
  after `--` and `git fetch` after `--end-of-options`: a raw edit's root
  may be relative, and one named `--upload-pack=…` ran its command
  (`a_source_named_like_an_option_runs_nothing`). A branch that cannot
  be made (the source already has one by that name checked out, say)
  leaves the copy and comes back as `Cloned.warning`.
- **Dirty means `git status --porcelain` says anything, untracked files
  included**, as in the app: a `.env` the repository does not ignore
  makes a clone dirty, so update, merge and push refuse it.
- **Update** merges the source's `HEAD` into the clone and leaves a
  conflict there; **merge** updates, then merges into the source, refusing
  a dirty source and aborting a conflict there; **push** updates, then
  `git push -u origin <branch>`. All three answer `CloneDone` or `Refused`
  with the app's words.
- **Removing a clone** (`RemoveClone`, which `remove-project` sends after
  the busy check) needs `fetch` or `discard` when the clone has
  uncommitted work or a tip the source lacks, and `discard` when git
  cannot read a clone that has a `.git` (git missing, a safe.directory
  refusal: it cannot tell, which is not nothing to lose); `fetch` runs
  `git fetch <clone> <branch>:<branch>` in the source, and a failure deletes
  nothing. `fetch` refuses a clone with uncommitted changes (it lands
  commits only; the app's `--fetch` deletes them, a divergence kept on
  purpose). The project goes first, then the folder; a folder already
  deleted by hand is no error (nothing to land or lose, `--fetch` too).
- **Roots are kept without `.` or `..`** (`zetty_model::paths::normalize`,
  lexical, in `OpenProject` and both sides of `is_cloneable_source`):
  `add-project .` in `~` would otherwise slip past the home guard and clone
  the whole home folder into itself.
- **The CLI finds a clone by its project name (`api/fix`) or id, or by its
  own name (`fix`) when only one clone has it**; `remove-project` takes the
  full name or the id only.

## Reach

- **Nothing listens outside Tailscale; no connection is trusted without an
  identity check.** Over Tailscale the peer's WhoIs is read before any byte
  it sent (`serve_peer`, 5 s at most), then `peers::admit` (the app's
  `PeerAdmission`, in order: unknown, this node, tagged, another user, not a
  `zetty-` name; any OS). A refusal is an `Error { Refused }` frame and a
  close. At most 64 tailnet connections are served or waiting at once
  (`MAX_PEERS`, the app's `maxConnections`); past that a peer is closed
  before its WhoIs. Over SSH the login is the identity: `zettyd relay` copies stdio to
  this machine's socket only if the socket and its directory are the user's
  own and the process answering is theirs (exit 1 otherwise, nothing
  forwarded; exit 3, one line, when no server runs). It creates nothing
  (`ServerDirs::locate`).
- **Transports** (`transport.rs`): a `Transport` is the server's tailnet
  node; every connection it brings is a Unix stream (the Go bridge splices
  tsnet's to a socketpair), served like a local one once admitted. The
  server protocol is on **47392** (`transport::server_port`); Other Macs'
  **47391** (`ZETTY_REMOTE_PORT`, `transport::app_port`) on the same device
  is admitted the same way and handed to the attached app (`AppIncoming`,
  taken with `TakeIncoming` within a few seconds, else refused in Other
  Macs' framing: "Zetty isn't open on <device>"). What either port serves is
  `serving.json` (`SetServing`, `zettyd serving`): `remote-machines.md` →
  "One Zetty device per machine". Debug builds carry a loopback stand-in
  (`ZETTY_TEST_TAILNET=<dir>`, `ZETTY_TEST_TAILNET_ME=<addr>`: sockets
  `<addr>-<port>.sock`, `whois.json` says who each address is, a dialler's
  first line is its address; `ZETTY_TEST_TAILNET_SIGNED_OUT=1` starts it
  only to sign in, `ZETTY_TEST_TAILNET_START_SECS` slows a start, and each
  start adds a line to `<dir>/starts`); a release build has none of it.
- **The Tailscale node** (`tailnet.rs`, the `tailnet` feature: `build.rs`
  builds `Bridge/tailnet` with Go into a C archive). It starts only with a
  saved sign-in or `ZETTY_TAILSCALE_AUTH_KEY_FILE` (a 0600 file of the
  user's: ephemeral, state in memory); a server never signed in opens no
  socket (`a_server_with_no_tailnet_state_starts_no_node`). It starts once
  the server is serving, since reading the sign-in can wait on a Keychain
  prompt (`a_slow_node_start_does_not_hold_up_local_clients`); `tailnet
  status` says it is starting meanwhile (after waiting 1 s), `Peers`,
  `Dial` and `logout` wait up to 5 s for it
  (`peers_and_dial_wait_for_a_node_still_starting`), and after a start that failed (an
  unreadable saved sign-in) says why until one succeeds; `logout` then
  forgets that sign-in (as the app's Sign Out does), so the next `login`
  starts over as a new device. A `logout` that outwaits those 5 s waits out
  the start and signs out the node it brought up, never answering signed
  out while it comes up signed in
  (`a_sign_out_during_a_slow_start_signs_that_node_out`). A locked login
  Keychain (`errSecInteractionNotAllowed`: started over SSH, or before the
  first unlock; `node_state::keychain_error`) is not unreadable: the state
  is `KeychainLocked`, the next `GetTailnet`, `Peers` or `Dial` tries the
  start again in the background (it asks no prompt), and Settings says it
  is waiting and offers no Sign Out, which would delete a sign-in that is
  fine (`a_locked_keychain_starts_the_node_once_unlocked`, 2026-12-20 bug
  sweep). A denied or cancelled prompt stays unreadable: trying again would
  ask again. `zettyd tailnet
  login` asks the running server to start it (one start at a time,
  `api::start_node`: two would save to one Keychain item) and returns the
  page to open;
  `status` and `logout` ask it too (exit 3 with no server). Once started it
  runs until the server exits; logout leaves it signed out. The sign-in is a
  login-Keychain item on macOS (service
  `co.webteractive.zetty.server.tailscale-state`, account `<state dir> @
  <hardware uuid>`, so a test server never finds the real one) and
  `<state>/tailnet-state` (0600) on Linux. The device is the machine's one
  Zetty device: `ZETTY_TAILNET_NAME` (any `zetty-` name) if set, else the
  name the app gave (`RenameTailnet`, kept as `<state>/tailnet-name`), else
  `zetty-<host name>`. The app's old sign-in moves here once
  (`AdoptTailnet`: the name is saved first, then the sign-in, and only
  then is the old device signed out, so a failed save gives nothing up;
  once the sign-in is saved the move finishes even if its fingerprint
  can't be kept, since resuming the old device would leave the saved
  sign-in and the running device apart and a retry would sign the adopted
  one out. zettyd then exits for launchd to restart it on it;
  `Adopted {restarting, old_device_left}`; the fingerprint in
  `tailnet-adopted` makes a repeat harmless). The device to sign out is
  taken before anything is saved: one still starting past `NODE_WAIT` is
  refused (nothing taken, the app retries next launch,
  `a_device_still_starting_is_not_replaced`), and a sign-out that fails,
  or no node after a failed start, answers `old_device_left: true`
  (`an_old_device_that_was_not_signed_out_is_reported`; the stand-in
  signs out only when `<net>/can-sign-out` exists). Local-only, as are `RenameTailnet` and `SetServing`.
  A tailnet peer is also refused `TailnetLogin`, `TailnetLogout` and
  `GetTailnetStatus` (the device carries this machine's Other Macs as
  well as its server); an SSH-relayed client, the owner, may still sign
  it in from afar. Tailscale's log lines reach
  `zettyd.log` with links blanked (`transport::tailscale_log_line`). The node's `TS_*`
  tuning (`prepare_env`, set first thing in `main`) never reaches a pane:
  `zt_prepare_env` sets it in Go's copy of the environment and puts libc's
  back as it was (`the_node_setup_leaves_the_process_environment_as_it_was`),
  and a server started from an older Zetty's pane, which passed the app's
  values on, keeps exactly those from its holders while a user's own
  value passes through (`panes_do_not_inherit_the_nodes_tuning`). The app ships zettyd
  with the feature (7m: `build-server.sh` passes `--features
  zettyd/tailnet`, its stamp covers `Bridge/tailnet`; `build.rs` gives
  cgo `CC="xcrun --sdk macosx clang -arch …"` on macOS, without which the
  Xcode build finds no SDK headers); since 2026-12-26 it is the only
  binary that links the bridge. Settings → the server's section shows the
  device read only (`ServerTailnetView`, wording in `ServerTailnetLine`,
  client `ServerTailnet`), polled every 2 s only while Settings shows
  Sessions (`isOnScreen`, as the grants rows); it is signed in and out
  under Other Macs. A node that failed to start (state `Off` with an
  `error`, such as an unreadable saved sign-in) reads "Could not start
  (<why>)".
- **`Join { name }`** turns a supervisor connection into one to that
  session's holder (`Joined`, then the holder's own protocol, starting with
  the client's `Hello`): for clients that cannot reach a holder's socket.
  The reader stops at the `Join`, so nothing meant for the holder is read as
  a request. An unknown name is `NotFound` and the connection carries on.
- **`Dial { peer }`** (a name, DNS name or address from `Peers`) turns a
  connection into one to another server on the tailnet (`peers::find`: a
  host name two devices share goes to the admitted one, then to a DNS name,
  its first label or an address match, then to one online); a peer `admit`
  refuses, or an offline one, is refused before dialling. Only this machine's own clients may
  dial: a tailnet connection is refused, and so is a relayed one, which
  `zettyd relay` marks with a `Relayed` frame before its client's bytes (a
  policy, not a boundary: an SSH user is the owner). `Peers` lists the
  `zetty-` peers with `admitted` and the refusal's words, each named by its
  MagicDNS label (`peers::listed_name`), which the tailnet keeps unique (a
  second `zetty-mac` is `zetty-mac-1`), not its host name: the app keys its
  `server:<name>` rows and dials by it, and two of our devices sharing a
  host name were one row that dialled either (2026-12-20 bug sweep).
  `TailnetStatus` names this node the same way.
- **The CLI**: `zetty-rs --server <target>` (or `ZETTY_SERVER`): `ssh:<host>`
  runs `ssh -T <host> "sh -c 'PATH=\"$PATH:$HOME/.local/bin\"; export
  PATH; exec zettyd relay'"` (`client::SSH_RELAY`, one argument) on one
  end of a socket pair (a command over SSH gets a non-login shell, and
  Ubuntu's adds `~/.local/bin`, where `install.sh` links zettyd, only at
  login; only `sh` sees the PATH change, since csh reads `$PATH:` as a
  modifier, and the single quotes pass through sh, bash, zsh, fish and csh
  alike, `ssh_reaches_a_box_whose_login_shell_is_csh`); anything else is a peer
  this machine's server dials. `zetty-rs servers` lists this server and its
  peers. An unreachable server is named, exit 3 (the CLI waits 30 s for a
  `Dial`, past the server's own worst case). Everything a server sends is
  printed with control characters as `?`: a peer's device name is another
  user's text.
- **Other servers in the app's sidebar (7n).** With `zetty-server` and
  `zetty-remote-machines` both on, `ServerPeersWatcher` asks this Mac's
  server every 10 s, off main (`ServerPoller`), for `Peers` (every `zetty-`
  device is a zettyd now, each with its `node` and `address`), and
  asks every admitted, online one for its `GetStatus` at once
  (`ServerPeers.statuses`: one slow peer never holds up the rest) through
  `zc_connect_peer` (local connect, `Dial`, then hello to the peer over the
  same stream; the dial gets at least 15 s, past zettyd's own 10 s, and a
  peer on another protocol hands back its newest version, shown as needing
  an update). Going offline closes an open view and ends its relays, so
  `ServerPeerTracker` keeps an online server online through two polls that
  miss it, and an unreadable `Peers` (this Mac's server restarting) changes
  nothing; an offline row keeps the time of its last online poll ("seen N
  ago"). Switching either setting off empties the rows at once, and a
  poll in flight is dropped (`ServerPoller`'s generation). Each becomes a
  `RemoteMachine` keyed `server:<name>` with the peer's name as its
  `address` and its `node`, and `MachineListing.oneRowPerMachine` merges
  them with the app's Other Macs rows in `AppDelegate`: one row per device,
  the app's while it answers, the server's otherwise. A
  pane's relay is `<app>/Contents/Helpers/zetty-rs --server <peer> attach
  --pane <id>` with `ZETTY_SERVER_DIR` set (`--server` keeps it with
  zetty-rs; a plain `attach` would go to the app's Other Macs), and
  `RelayProcesses` finds it by `<peer>:<id>` to end it. The line runs
  through a shell, so `serverRelayCommand` lets in only a `zetty-` name of
  letters, digits and dashes and a hex pane id; a server whose name fails
  that (`isUsableServerPeer`) shows a placeholder saying so, not panes
  whose relay never starts. Server machines are
  see-and-type only: `takesCommands` stays false, so no layout edits, and
  the disabled edits say it is a Zetty server (not "update it"); `zetty
  remote run` naming one (a listed server row, `ssh:<host>`) says to use
  `zetty --server` (`RemoteRunPolicy.serverHint(for:servers:)`). The
  release zettyd has no loopback tailnet (debug only), so the app is
  checked against two hand-run debug servers, one in the test app's
  server directory, on a `ZETTY_TEST_TAILNET` with `zetty-one` and
  `zetty-two` in its `whois.json`.
- **SSH servers in the sidebar (7p).** `zetty-server-ssh-hosts` (Settings →
  Sessions, "SSH servers") names servers reached over SSH, listed while
  `zetty-server` is on, Other Macs or not; tailnet peers are asked only
  with Other Macs on (`apply(socket:tailnet:sshHosts:)`). `zc_connect_ssh`
  runs `ssh -T -o BatchMode=yes -o ConnectTimeout=… -- <host>
  <SSH_RELAY>` on a socket pair and owns
  that ssh (killed and reaped on `zc_close`): BatchMode, so a poll never
  waits on a password or host-key question, and such a host shows offline.
  ssh gets `ConnectTimeout=10` and the hello waits the request timeout
  plus those 10 s, so a slow login (a jump host) still connects.
  The pane's relay (`zetty-rs --server ssh:<host> attach`) stays
  interactive. A host is `[A-Za-z0-9_][A-Za-z0-9._@-]*`, at most 255 bytes
  (`SSHServerHost.isValid`, `is_ssh_host` in zetty-client): never an
  option, nothing a shell reads, since the relay line runs through one.
  The watcher keeps one connection per host between polls (no ssh login
  every 10 s), drops it when a request fails and tries once afresh, and
  closes it when the host leaves the list or watching stops, taking it out
  of the cache inside a background block so main never holds the last
  reference (freeing one kills and reaps its ssh). A
  host's row is `server:ssh:<host>`, so `peer(of:)` is `ssh:<host>` and
  7n's tracker, relay command and `RelayProcesses` teardown apply as they
  are. Rows go through `ServerPeerRows`, the last poll kept whole and
  filtered by the settings in force, so a host taken off the list goes at
  once, its relays with it, and one put back (or Other Macs turned on
  again) returns at once rather than at the next poll that changes; closing
  a view keeps its panes connected, as for any machine (they age out).
  Checked against the Lima VM through an `ssh` wrapper on the test app's
  PATH that adds the VM's ssh config: one ssh carried every poll, the
  relay sized the VM's pane to the app's, and removing the host left no
  ssh behind.
- **Tests never sign in to Tailscale.** The app's server tests
  (`ServerFixture`) run `Derived/server/zettyd`, which carries the node
  since 7m: never send it `TailnetLogin` (it starts a real node and asks
  Tailscale for a sign-in page); `GetTailnet` and `TailnetLogout` start
  none. The real node's e2e tests are
  `#[ignore]` and need `ZETTY_E2E_TAILSCALE_AUTH_KEY_FILE` (an untagged,
  reusable, ephemeral key): `cargo test --features tailnet -p zettyd --test
  tailnet_node -- --ignored`. Without a saved sign-in nothing touches the
  Keychain but a read; a test that does start a non-ephemeral node leaves an
  item under a temp account: delete it
  (`security delete-generic-password -s co.webteractive.zetty.server.tailscale-state`).

## Service

- `zettyd service install [--bin-dir D] [--no-start]` writes a LaunchAgent
  (`~/Library/LaunchAgents/co.webteractive.zetty.server.plist`) or a systemd
  user unit (`~/.config/systemd/user/zettyd.service`) running
  `D/zettyd serve --holder D/zetty-holder` (`D` defaults to zettyd's own
  folder), then loads it (`launchctl bootout` + `bootstrap gui/<uid>`, a
  refused bootstrap tried again for 3 s: launchd says "5: Input/output
  error" while still taking the old job out;
  `systemctl --user enable` + `restart`, and `loginctl enable-linger` so it
  runs with no one logged in). Run again, it rewrites and restarts.
  `uninstall`, `restart`, `status` (one line) as named.
- **A restart or stop must never end a holder**: the plist sets
  `AbandonProcessGroup`, the unit `KillMode=process`. Drop either and every
  pane dies with each update. `real_restart_keeps_the_holders` proves it.
- launchd and systemd give a service no `SHELL` and a bare `PATH`, so the
  unit pins `SHELL` (the login shell from the password database when unset),
  `PATH`, `LANG` and any `ZETTY_SERVER_DIR`/`ZETTY_STATE_DIR`/
  `ZETTY_CLONES_DIR`/`ZETTY_PROBE_SECS`/`ZETTY_APP_HOME` set at install.
  launchd also gives the account's `HOME`, which panes keep (their agents'
  logins live there), so the app files zettyd reads (`~/.zetty/handoffs` at
  the hibernation handover, `agent-accounts.json` for a core job's logins)
  come from `sessions::app_home()`: `ZETTY_APP_HOME`, else `HOME`. A test
  copy's identity sets it to its own home; without it a test copy read the
  real app's handoffs and logins (2026-12-30). Output goes to
  `<state>/zettyd.log`. A server with no `SHELL` all the same starts a
  pane with the password database's login shell too, `/bin/sh` only
  when it names none (`sessions::login_shell`).
- Tests fake the tools (`ZETTY_LAUNCHCTL`, `ZETTY_SYSTEMCTL`,
  `ZETTY_LOGINCTL`), the home and the label (`ZETTY_SERVICE_LABEL`). The
  real run is opt-in: `ZETTY_E2E_SERVICE=1 cargo test -p zettyd --test
  service real_` (macOS from a made-up home; Linux must use the real
  `~/.config/systemd/user`, under the label `zettyd-e2e`, removed after).

## Install and update (Linux)

- `Server/scripts/package-linux.sh` (on Linux) builds
  `dist/zetty-server-<v>-linux-<arch>.tar.gz` (`zetty-server-<v>/` with
  `bin/`, `share/zetty/mods/zetty-bridge/`, the notices, `licenses/`,
  `install.sh`) and `dist/SHA256SUMS` (every tarball of that version in
  `dist/`), `--release --locked`, the `tailnet` feature on zettyd alone (a
  second cargo build: one shared build would put the Go bridge in zetty-rs
  and the holder too, and the script refuses one that does). `x86_64` or
  `aarch64` cross-builds the other arch: that target's gcc and libc from
  apt (`gcc-x86-64-linux-gnu libc6-dev-amd64-cross`), its Rust target,
  libghostty-vt from `fetch-ghostty.sh <arch>-linux`, and `TARGET_CC`,
  which zettyd's `build.rs` hands to cgo. The version comes from `cargo
  pkgid`, since a cross-built zettyd does not run there, and is the app's
  (`releasing.md`); `--version X.Y.Z` builds at another one for a local
  release (through `set-version.sh`, with `Cargo.toml` and `Cargo.lock`
  put back afterwards). Copying the tree
  into the VM from macOS needs `COPYFILE_DISABLE=1 tar`, or `._*` files
  land in the tarball. The release attaches both; if the app's release
  already has a `SHA256SUMS`, the server's line goes into that one file.
- `install.sh` puts it at `${XDG_DATA_HOME:-~/.local/share}/zetty/versions/<v>`
  with `current -> versions/<v>`, links `~/.local/bin/{zettyd,zetty-rs}`
  to `current/bin`, then runs `zettyd setup` and `zettyd service install
  --bin-dir <data>/zetty/current/bin` (setup first: the service's first
  start repeats it, and two at once race on the same files). A setup step
  failing still installs the service, then exits 1 naming `zettyd setup`.
- `--help`, `-h` or `help`, after any verb or none, prints the usage on
  stdout and exits 0 (2026-12-23; `zettyd update --help` was "unknown
  argument"). An unknown argument still exits 1 with the usage.
- `zettyd update [--from TARBALL] [--check]` reads the app's releases,
  newest first, and takes the newest with a `zetty-server-<v>-linux-<arch>`
  tarball and a `SHA256SUMS`: releases are tagged with the app's version,
  the tarball carries the server's, and an app-only release is passed over
  (`ZETTY_UPDATE_URL` overrides the GitHub API URL, a list of releases or
  one release; `file://` for tests),
  or a tarball with `SHA256SUMS` beside it. Through `curl` (https only,
  redirects too: `--proto-redir =https`), `sha256sum` and `tar`, no
  crates. A version older than the installed one is refused (`--from`) or
  nothing to do (the feed). Nothing changes until the tarball matches its
  sum, unpacks with `zettyd`, `zetty-holder` and `zetty-rs` in its `bin`,
  and its `bin/zettyd --version` says that version; then `current` flips
  by renaming a new link over it, the service restarts (holders stay), and
  only the new and previous versions are kept. A restart that fails is
  reported as such, after the flip; a supervisor not running 2 s later
  (`ZETTY_UPDATE_SETTLE_MS` in debug builds) sends `current` back to the
  previous version and restarts again. One update runs at a time
  (`<data>/zetty/update.lock`, flock): a second is refused, so it never
  prunes the first's work folder or replaces a version it just made
  current. macOS refuses: the server updates with the app.
- **A session the server starts itself gets `xterm-256color` where the box
  has no Ghostty terminfo** (`pty::default_term_in`): the holder looks where
  ncurses does (`$TERMINFO`, `~/.terminfo`, `$TERMINFO_DIRS`, the system
  directories, by letter or hex) and keeps `xterm-ghostty` only when found.
  A Linux install ships none, and with `xterm-ghostty` there `clear`, vim
  and less refused to run ("unknown terminal type", found on the VM in
  7p). The app's own panes pass TERM and TERMINFO themselves.
- **Hooks, the mod and units name `current/bin`, never `versions/<v>/bin`**
  (`update::stable_bin`, used by `setup::bin_dir` and `zetty-rs hooks
  install`): Linux's `current_exe`
  resolves the link, and a versioned path dies with the next prune.

## libghostty-vt and Zig

The crate is `libghostty-vt` from libghostty-rs, pinned by git rev in
`Server/Cargo.toml` (its crates.io release needs Zig 0.15.2, which cannot
link against the macOS 26.4 SDK: ziglang/zig#31669). It links a library
`Server/scripts/fetch-ghostty.sh` builds from Ghostty's `vt-1.1.0` release
with Zig 0.17 (`Server/mise.toml`) into `Server/.ghostty` (`GHOSTTY_DIR`,
set in `Server/.cargo/config.toml`). `deny.toml` allows that one git source.
Only `crates/zetty-holder/src/vt.rs` names the crate: its API is pre-1.0.

## Build and test

- Tests that start a server make their directory 0700 themselves: Ubuntu's
  umask 002 leaves a new temp dir group-writable, which zettyd rightly
  refuses (all CLI tests failed on Linux only, 2026-12-19).
- Run the Linux pass with `cargo test --no-fail-fast`: by default cargo stops
  at the first failing test binary and the rest never run.
- The CLI tests build `zettyd` only when it is missing: after changing
  zettyd, run the whole `cargo test` (or `cargo build` first), or a lone
  `cargo test -p zetty-cli` runs the old binary.
- Run the suite and clippy with and without `--features zettyd/tailnet`
  (Go needed for the second: the VM has Go in `/usr/local/go`).

See DEVELOPMENT.md → "Zetty server (Rust)". `cargo test` in `Server/` runs
everything; the zettyd and CLI tests start real supervisors and holders.
CI: `.github/workflows/server.yml` (macOS and Ubuntu, plus cargo-deny).
