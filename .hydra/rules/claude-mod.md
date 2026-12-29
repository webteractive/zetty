---
paths:
    - "Mods/**"
    - "Sources/ZettyCore/Agents/AgentUsage.swift"
    - "Sources/ZettyCore/Agents/ModInstall.swift"
    - "App/Sources/App/AgentUsageWatcher.swift"
    - "App/Sources/App/ModInstaller.swift"
    - "Sources/ZettyCore/Accounts/AccountLimits.swift"
commands:
    - "claude plugin validate"
    - "claude plugin test"
triggers:
    - "changing any file of a mod under Mods/ — bump version in its plugin.json in the same change"
    - "changing Zetty's Claude Code mod or what it reports"
    - "adding chrome fed by agent usage (rate limits, cost, context, turn outcome)"
---

# Claude Code mod (zetty-bridge)

> Feature deep-dive, kept out of `CLAUDE.md` / `AGENTS.md`. This file is
> authoritative: edit it here, then run `hydra sync`.

Zetty ships a Claude Code **mod** — a TypeScript hooks module that runs INSIDE
the Claude Code process — at `Mods/zetty-bridge/`. It reports what the classic
hooks cannot see (context fill, cost, rate limits, why a turn ended).

What reads it: the account chip and pickers (rate limits), every status dot
(a failed turn), the needs-attention notification (its message), and the
agent resume line (session id). The Sessions view's COST column was removed.

Pure model in `ZettyCore`: `AgentUsage` + `AgentUsageStore` (the snapshot and
its change detection), `AccountLimits` + `AccountLimitLabel` (limits per
account, and how they read), `AgentStatus.displayed` (the errored overlay),
`ModInstall` (when to copy, what the variable holds). App layer:
`ModInstaller`, `AgentUsageWatcher`, `TerminalViewController.applyAgentUsage`.

## Do not show the context window in Zetty's chrome

A status-bar readout (`ctx 15%`) shipped in v0.1.49 and was removed the same
day. **Claude Code's own status line already shows context fill, inside the
pane it describes**, so a second copy in Zetty's bar was a duplicate one line
away, and it only ever described the focused pane. The same reasoning covers a
context figure in a tile's status line or the Sessions view: the tile already
contains the pane that shows it.

What Zetty's chrome is for is what Claude Code CANNOT show: state across
panes and across accounts. Rate limits belong to an account rather than a
pane, and an errored turn matters in a pane you are not looking at. Before
adding chrome fed by the snapshot, check whether the harness's own status line
already carries it for the pane in view.

## Any change to a mod bumps its version  ← not optional

**If any file under `Mods/<name>/` changes, bump `version` in
`Mods/<name>/.claude-plugin/plugin.json` in the same change.** Hooks, the
manifest, `hooks.json`, a contract under `types/` — all of it. Only `tests/`
is exempt, because tests are never copied out.

`ModInstall.needsInstall` compares the bundled version with the installed one
and nothing else. A mod edited under an unchanged version is therefore never
copied to `~/.zetty/mods`: the app builds, installs and restarts cleanly, and
every Claude pane goes on running the OLD mod. Nothing fails and nothing logs,
so it reads as "my change did nothing".

- Patch for a fix, minor for a new field or hook. A change to the snapshot
  that an older reader cannot parse also bumps `v` in the snapshot and
  `AgentUsage.supportedVersion` — that is a different number with a different
  job.
- Check before committing: `git diff --stat HEAD -- Mods/` lists a mod file
  other than a test, so `git diff HEAD -- 'Mods/*/.claude-plugin/plugin.json'`
  must show the `version` line changed.
- After installing, confirm the copy took:
  `grep version ~/.zetty/mods/zetty-bridge/.claude-plugin/plugin.json`.

## The path, end to end

1. `ModInstaller` copies the bundled mod to `~/.zetty/mods/zetty-bridge` and
   puts `CLAUDE_CODE_PLUGIN_DIRS` into every new pane's environment
   (`ModInstaller.paneEnvironment`, laid on by `surfaceEnvironmentProvider`).
2. Claude Code loads the mod. On session start, every turn-state change
   (see "What the mod reports") and every `session.measure` it rewrites
   `~/.zetty/agent-usage/<SURFACE-UUID>.json`.
3. `AgentUsageWatcher` polls that directory (1s, mtime-gated) and hands each
   batch to `applyAgentUsage`, which stores it and requests a coalesced
   refresh ONLY for what moved: dots when a turn's failed state flipped, the
   status bar (tile footers in tile mode) when an account's limits moved a
   whole point.

## Rules

- **The mod and the hooks both report; the newest report wins** (Glen,
  2026-11-15; spec `2026-11-14-agent-status-signals-design.md`). Each report
  carries its time (the snapshot's `turn.at`, the hook line's `ts`), and
  the board (`zetty_model::agents`) keeps the newest per pane, a tie going to the mod. With
  times, the mod and the hook for the same moment agree and a late duplicate
  is older and loses, so the dot can't flicker between them. The hooks stay
  installed as the fallback: **the mod can be skipped silently** — it may
  fail to load, a preserved session may predate it, `zetty-claude-mod` may be
  off, and **a mod earlier in the chain can pass an event on past it**
  ("zetty-bridge: its classic.Notification hook was skipped.
  cc-plugin-sec-default runs first and sent the event on past it",
  2026-11-15). Codex and Hermes have no mod at all.
- **What the mod reports (0.7.0; loops 0.7.1)**, each written BEFORE `next` so a later
  mod that stops the chain can't hide it: `turn.start` → running;
  `classic.PreToolUse` / `classic.PostToolUse` → running (written only when
  the turn wasn't running, so not per tool call; this is what turns a pane
  green after an approval or a subagent/background wake);
  `classic.PermissionRequest` → `waiting` with the tool's NAME as the
  attention message, never its input (Notification Center keeps what it
  shows, and a command or path can hold a secret; 0.7.2), always written: a
  new request is a new moment;
  `classic.Notification` → `waiting` for `permission_prompt` /
  `elicitation_dialog`, otherwise the message only (decisions only:
  `idle_prompt` is not "needs you"); `classic.StopFailure` → idle with
  reason `error`; main-loop `turn.complete` → idle with its reason;
  `session.end` → ended (`clear` → idle). `turn.at` (ms) is stamped on each
  transition and not on `session.measure`. An older Zetty reads `waiting`
  as idle; `SNAPSHOT_VERSION` stays 1. **Loops (0.7.1):** a permission
  request or decision notification records its loop (`agent_id`, else
  `main`) in `waitingLoops` and writes it as `turn.loop`; a tool event only
  marks the turn running once no other loop's prompt is open (a parallel
  subagent's tool call must not clear another's prompt). `session.start` also
  stamps `turn.at`. `classic.PreToolUse`/`PostToolUse` are often skipped
  here by another mod earlier in the chain (cc-plugin-sec-default, seen
  2026-11-16), so the settings hooks carry the same loop rule. `classic.PreToolUse`'s `e` is the
  tool-call envelope and can't be fired from a test, so it shares
  `toolActivity` with PostToolUse, which is tested. The state writes never
  throw (`moveTurn`): these classic hooks gate tool calls.
- **The mod is loaded from the COPY, never from inside `zetty.app`.** Claude
  Code writes `.claude-plugin/types/` and a `tsconfig.json` beside any mod it
  loads from disk; inside the bundle that breaks the signature. Both are
  gitignored under `Mods/` for the same reason — loading the repo copy with
  `--plugin-dir` lays them there.
- **The copy overwrites file by file, manifest LAST.** A running Claude watches
  the folder and hot-reloads when it settles; deleting the folder first hands
  it a missing module, and writing the manifest first would make a copy that
  was cut short pass as current.
- **The mod cannot append.** `$.fs.write` replaces a whole file, which is why
  there is one snapshot file per pane rather than lines in
  `agent-events.jsonl`. The write is not atomic either: `AgentUsage.parse`
  returns nil for a file caught mid-write and the watcher does not record its
  date, so the next tick reads it again.
- **A snapshot file alone is never trusted.** It outlives a Claude killed
  without `session.end`. `AgentUsage.isShown(foreground:)` requires the
  foreground probe to still see `claude`; with no probe (`preserve-sessions`
  off) the snapshot's own `ended` state is all there is. The watcher deletes
  files for surfaces Zetty no longer has — but not while the surface set is
  EMPTY, which means "not restored yet", not "every pane closed".
- **`session.measure` is a machine-driven event source** and falls under the
  Chrome refresh rules. `AgentUsageStore.apply` reports a change only when
  something a view SHOWS moved: token counts and cost tick many times inside
  one percent and are excluded from the comparison (`AgentUsage.visible`). A
  cost crossing a cent boundary once woke the chrome mid-turn in a test; that
  is what the exclusion is for. The first view to read the store must refresh
  only on a `true` from `apply`, through `setNeedsChromeRefresh`, and anything
  it puts in the status bar must hold its width (see `chrome-layout.md`:
  nothing in `pillStack` may change width on a timer).
- **A pane's environment is captured once.** `zetty-claude-mod` and the
  variable apply to panes spawned afterwards; an agent already running, or any
  agent in a preserved session created earlier, keeps what it started with.
  `zetty run` inherits the pane's environment, so account launches carry the
  variable without help. A project that sets `CLAUDE_CODE_PLUGIN_DIRS` itself
  replaces the mod's value in its panes, so `surfaceEnvironmentProvider`
  puts Zetty's path back beside it.
- **Per pane, never process-wide (2026-11-13).** `applyEnvironment` used to
  `setenv`/`unsetenv` these variables on Zetty itself, and turning the mod off
  then reloading crashed in `ghostty_config_finalize` every time: libghostty
  copies `environ` once in `ghostty_init` and reads that copy for every later
  pane (`surfaces-and-memory.md`). Now its first call, before any pane, takes
  the inherited `CLAUDE_CODE_PLUGIN_DIRS` out of the process (keeping the
  user's own folders) and every call only recomputes `paneEnvironment`.
- **A `settings.json` `env` block beats the process environment.** Claude
  Code applies `env.CLAUDE_CODE_PLUGIN_DIRS` from a config dir's
  `settings.json` OVER the variable Zetty sets, so a user who lists their own
  mods there (warden, hydra) dropped the bridge from every pane: no snapshot
  was written anywhere and limits, the errored dot and the tools were silently
  off. `ModInstaller.syncSettings` merges the mod into that list in the
  default dir and every Claude account dir (`ModInstall.settingsLoadingMod`,
  pure: a settings file without the key is left alone), at launch, on reload
  and when an account is created. Testing a mod by exporting the variable is
  fooled the same way — pass it through `claude --settings '{"env":{…}}'`.
- **The mod reads only variables spelled as string literals** (`ZETTY`,
  `HOME`, `ZETTY_SURFACE`, `ZETTY_CWD_FILE`, `CLAUDE_CONFIG_DIR`) — the engine
  refuses a computed name. The surface is validated as a UUID before it becomes
  a path, in the mod and again in `AgentUsage.parse`.

## What the chrome shows, and the rules behind each

- **Limits belong to an ACCOUNT, not a pane.** Every Claude pane on a login
  reports the same windows, so `AccountLimits` keeps the newest report per
  account id (`@default` for the default login) and persists it
  (`account-limits.json`, beside the accounts file) — the moment of choosing
  an account for a new pane is exactly when none may be running on it. A
  report with NO windows is ignored, never stored: the harness reports none
  before its first response, and that must not wipe what another pane said. A
  window whose `resetsAt` has passed is dropped on read.
- **The account is resolved from the snapshot's `config`**, through the same
  `AgentAccountResolver.accountID(forReportedConfigDirectory:)` the hook's
  report uses. A missing `config` names nothing and records nothing.
- **The chip is quiet below 70%.** `AccountLimitLabel.chip` is nil until the
  highest window is worth a glance; the name keeps the account's own hue and
  only the appended window takes the attention / error token, so identity
  never changes colour with usage. `StatusBarView.accountTitle` is shared by
  the status bar and `TileStatusLineView`.
- **Errored is an overlay on idle, never a reported state.** The reports
  carry idle; `AgentStatus.displayed` returns `.errored` only
  for an idle (or stateless) pane whose snapshot says the last turn ended in
  `error` or `refusal`. Running and needs-attention always win, and `aborted`
  is the user's own interrupt. Roll-up order: needs-attention, errored,
  running, idle.
- **A failed turn notifies, but does not badge.** The Dock badge counts panes
  waiting on you and clears when one is visited; an error does neither.
- **The first batch never notifies.** `AgentUsageWatcher` flags the read made
  at `start()`: those snapshots describe turns that ended before this launch,
  the same reason the hook replay stays silent.
- **The attention message is the report's own when it carried one** (a Codex
  approval notice, the mod's report), else **read from the FILE at
  notification time** (`attentionMessage(for:)`), not from the store, and
  only while that snapshot is shown and `waiting`: `session.end` clears the
  attention (0.7.2), and an older snapshot's leftover question must never
  name a later agent's prompt. The mod's
  `classic.PermissionRequest` / `classic.Notification` hooks write the
  snapshot BEFORE calling `next`, so when the settings hook beneath raises
  needs-attention first (the hook watcher polls every 0.5 s, the usage watcher
  every 1 s) the file is already there. The
  message is flattened to one line and capped at 200 characters in
  `AgentUsage.parse`, because it lands in a notification.
- **Tile dots are retuned in place** (`TileGridView.updateStatuses`, on the
  coalesced refresh). Before this they only moved when the grid was rebuilt.

## Writing the mod: what the engine refuses

Each of these failed validation or a load before it was learned; none is
obvious from the API's types.

- **Everything that touches `$` or `on` lives in ONE file,
  `hooks/register.tsx`.** The engine follows `$` only into functions declared
  in the same file, never across an import — a helper in another module that
  takes `$` makes the whole mod fail to load. `hooks/panes.ts` is therefore
  PURE (parsing, labels, the limit rule) and is the only other module.
- **One unmatched hook per event.** A second `on("session.start", …)` without
  a matcher is refused, so the pieces expose `startCommands` / `startTools` /
  `startBand` and the single `session.start` hook calls each, with its own
  `.catch`, so one failing to start costs neither the others nor the session.
- **Matchers are literals.** `{ tool: name("show_file") }` validates as
  `tool=?` and matches nothing the engine can name; each tool's full name
  (`mcp__zetty-bridge__show_file`) is spelled out.
- **`$.env.get` takes a string literal.** The variables are `ZETTY`, `HOME`,
  `ZETTY_SURFACE`, `ZETTY_CWD_FILE`, `CLAUDE_CONFIG_DIR`, `ZETTY_BIN`,
  `ZETTY_CLAUDE_TOOLS`. `ModInstaller.applyEnvironment` computes the last two
  per pane (`paneEnvironment`).
- **State a drawing reads is in `$.state`**, declared in `types/index.d.ts`
  (named by `plugin.json`'s `types`), never a module variable: a hot reload
  keeps the former and restarts the latter. A render hook only reads; writes
  come from handlers and other events through `update`.
- **A file with JSX is `.tsx`**, and `hooks.json` names it. When a module is
  renamed, `ModInstaller.copyTree` sweeps what the bundle no longer ships out
  of `hooks/` and `types/` — after the new files, before the manifest.

**In-pane UI is Claude Code's surface, not Zetty's**: it uses the surface's own
elements (`$.ui.resolve(e)`), not `ZTheme`. Every render hook returns
`next(e)` when it has nothing to show. Tests mount each drawing on both
`terminal` and `desktop`, which validates the tree against each surface's
rules — it does not show what it looks like, and nothing here has been looked
at in a real pane yet.

**The mod reaches Zetty only through the control CLI** (`zetty(...)` runs
`ZETTY_BIN`): no new IPC. `list_panes` and the fleet sidebar filter
`zetty status --json` to the project containing this pane, so the rest of the
workspace is never handed to the model. `read_pane` answers only for panes
`open_pane` returned in this load of the mod.

**The pane commands are top-level and Claude-only** (Glen, 2026-10-15):
`/z-reload`, `/z-hibernate [project]`, `/z-handoff [account]` and `/z-open`, registered
beside `/zetty` and answered by their own `command.run` hooks. They are
`z-` prefixed rather than `/zetty <verb>` so each is one word in the
typeahead, and the prefix keeps them clear of Claude Code's built-ins. They
were `/zetty-reload` and so on until 0.5.3, renamed because the prefix was
long to type (Glen, 2026-10-17); `/zetty` itself kept its name. Codex
and Hermes have no mod, so they have no equivalent; the CLI verbs underneath
(`restart-agent`, `hibernate`, `edit`) work for any caller. None is
`immediate`, so each waits for a turn in flight to end.

- **`/z-reload` passes `--force`**: see `agent-pane-refresh.md`.
- **`/z-hibernate` never adds `--force` itself.** A first version did
  when `status` showed only agents busy in this project (this pane's own
  Claude counts as busy, so every unforced hibernate of it is refused). Run
  for real, it hibernated a project with a `sleep` running and killed it:
  `pollForegroundAgents` returns early while Zetty is not the active app, so
  the map behind `status` (and behind the app's own busy refusal) was frozen
  and showed no tools at all, and `/z-open` had just made the editor
  frontmost. Busy is the app's call: `cliRefusal` now takes a fresh reading
  for each such request (`control-cli.md`), which the mod cannot.
  A refusal is passed on with `Run /z-hibernate <name> --force`. The
  name is every non-flag word (`hibernateArgs`), so names with spaces work
  unquoted.
- **`--self <pane>` also picks the project out of several of one name**
  (`WorkspaceModel.projects(named:containingPane:)`). `/z-hibernate` in one of
  two projects named "bunker" (a clone, say) was refused with "2 projects
  named "bunker" — use the sidebar" (Glen, 2026-12-09); the asking pane is in
  exactly one of them. A pane in neither leaves the refusal as it was.
- **For its own project it names itself (`--self <pane>`) and compacts
  itself.** Before this, hibernating this project always needed `--force`
  (this Claude is busy running the command), and Zetty then typed `/compact
  …` into a Claude still inside that command's turn, where it sat in the box
  unsent: the person saw a string pasted into the chat and nothing else
  (Glen, 2026-10-17). Now Zetty leaves the asking pane out of the busy check
  and types nothing into it, and answers `compact` when it has a handoff to
  write. The command then calls `$.session.compact` with
  `HANDOFF_INSTRUCTIONS` (held equal to Zetty's by a Swift test), and Zetty
  puts the project away when the transcript shows it.
- **That compaction runs from `$.clock.after`, not from the hook.** Claude
  rejects `session.compact` inside `command.run` ("it would compact under
  the turn this hook is holding"), and a local command's turn fires no
  `turn.complete`, so the error's own advice does not apply. A 300 ms timer
  started by the command runs after it has returned, and the call resolved
  with the compaction done (claude 2.1.301). Asking Zetty FIRST is
  deliberate: a busy refusal then costs nothing, where compacting first
  would have summarised the chat of a project left awake. A compaction that
  fails or is skipped calls the hibernation off with `zetty wake` and says
  so in a toast.
- **`/z-handoff [account]` asks Zetty first, then submits the brief
  request as this Claude's own prompt** (`$.prompt.submit`, from
  `$.clock.after(300)`, for the same reason the hibernate compaction runs
  from a timer). It calls `zetty handoff --pane <me> --self [--to <name>]`,
  which answers with the prompt to submit; Zetty then waits for the brief,
  quits this Claude and starts the new session. A submit that fails calls it
  off with `--cancel`. See `agent-handoff.md`.
- **`/z-open` opens the project ROOT**, not the pane's cwd: it is the
  project the person asked for. A scratch pane's root is just home, so it
  falls back to the pane's working directory (`openProjectInEditor`).

**The clone band asks twice.** `Merge into source` changes the source repo
and `Push branch` pushes to origin; the CLI verbs behind them ask nothing, so
the band holds a `cloneStep` (`idle` → `merge`/`push` → run) and only the
second press runs `zetty merge-clone` / `push-clone`. Zetty already shows a
`CloneWarningBanner` outside tile mode; the band is what a TILE has, and
`Hide` drops it for the session. It reads `cloneOf` from `zetty status --json`
once, at `session.start`. Those two verbs get a 120 s timeout rather than the
10 s every other call has — they run git over a whole repository.

**`ZETTY_BIN` falls back to `zetty` on `PATH`.** A pane opened before Zetty
injected the variable has only that, and every preserved session predates it.

## Verifying

```sh
claude plugin validate Mods/zetty-bridge
claude plugin test Mods/zetty-bridge
```

Loading was verified headless: with `ZETTY=1`, a `ZETTY_SURFACE` and
`CLAUDE_CODE_PLUGIN_DIRS` set, `claude -p` wrote a snapshot with no prompt,
`claude -p "/zetty panes"` listed the real project's panes through the
installed app, and the model named all four tools when asked.
The mod API is early access and moves between Claude Code releases; a module
that fails to load is skipped and nothing else changes, which is why no
existing hook was removed.

The wider plan — account limits, an errored dot, in-pane UI, agent tools — is
`docs/superpowers/specs/2026-10-04-claude-mod-integration-design.md`.
