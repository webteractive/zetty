---
paths:
    - "App/Sources/App/TerminalViewController+AgentHandoff.swift"
    - "App/Sources/App/TerminalViewController+AgentJobs.swift"
    - "Server/crates/zetty-agent-core/src/pane_handoff.rs"
    - "Server/crates/zettyd/src/pane_handoff.rs"
commands:
    - "zetty handoff"
triggers:
    - "handing a pane's work to a fresh agent session or another account"
    - "changing /z-handoff, the pane's handoff button, or zetty handoff"
---

# Handing a pane's work to a fresh session

> This file is authoritative: edit it here, then run `hydra sync`.

The pane gutter's hand-off button, `zetty handoff (--pane|--cwd) [--to
<name>]` and the Claude mod's `/z-handoff [account]` hand a pane's work to a
fresh session. Glen asked for it on 2026-10-18: write a temporary handoff
markdown, exit to the shell, start a new session on the same or another
account, and have it read the file.

**The flow is the agent core's** (`zetty-agent-core`, `pane_handoff.rs`): run
in the app's copy of the core for a zmx pane, and in zettyd for a Server
Project's server pane, so that pane's handoff finishes with the app quit
(`zetty-rs handoff`). A server pane of a project not switched is the app
core's, as a zmx pane is (`ServerProjectScope.zettydHolds`: zettyd's
workspace does not hold it). The app only asks and shows (`+AgentJobs`, `+AgentHandoff`):
`agentJobRoute` picks the core (`CoreRequest.handoff`, the pane's facts as
the app knows them) or zettyd (`handoff` on its socket), always off main,
and the job's `jobStarted` / `jobFinished` (the core's events, or zettyd's
`agent_job` push through `ServerAgentFeed`) cover the pane, uncover it and
show a failure sheet. Before 2026-12-29 the flow was Swift timers on main
(`AgentHandoff`, `checkHandoffBrief`, `relaunchAgent`).

It is NOT the hibernation handoff (`hibernation-handoffs.md`), which
compacts the conversation in place and resumes that same conversation on
wake.

## Why a file, not a resume

- **Each account keeps its own transcripts**, so another login cannot
  `--resume` this conversation, and a Codex cannot resume a Claude's. The
  brief is plain markdown, which is also what lets the target be either
  harness (Glen chose Claude or Codex). It is written to
  `~/.zetty/transfers/<pane>.md` (the app's `SURFACE-UUID` for a zmx
  pane, zettyd's 32-hex id under zettyd's home for a server pane): one per
  pane, so a second handoff
  of the pane replaces it, and outside the project, so nothing lands in git.
  The folder is created `0700`, like the hibernation handoffs' store: a
  brief holds whatever the conversation did, and `~/.zetty` is readable by
  every account on the machine.

## The flow (the core's)

1. **The agent is asked to write the brief** (`write_prompt`, one line,
   because a newline typed into a harness's box submits it half-written).
   From the button or the CLI, the core types it before it answers: a draft
   or a question in the box is never typed over, and is a refusal ("nothing
   was handed off: …"); a turn in progress is interrupted only after the GUI
   asked (`confirmInterruptingForHandoff`, on the core's `declined`) or the
   CLI passed `--force`. From `/z-handoff`, the CLI is called with `--self`
   and answers with the prompt as `.text`, and the mod submits it with
   `$.prompt.submit` 300 ms after its command returns. Nothing can type into
   a Claude that is running the command that asked: a `/compact` typed there
   for hibernate sat unsent in the box (2026-10-17). A prompt the mod cannot
   submit calls the handoff off with `--cancel` (`cancel_handoff`).
2. **A 1 s loop waits for the brief**: the file is there, non-empty,
   unchanged since the last tick, and the agent is at rest. For Claude that
   is its hook status not being `running` (the hooks reach the core as
   `ObserveHook`, from `handleAgentEvents` for a zmx pane, and zettyd's own
   reports for a server pane), since its box looks the same while it works.
   Codex's one hook is turn ended, so its screen decides. A Claude with no
   hook status at all needs the file unchanged for 5 ticks and its screen at
   rest. It gives up after 10 minutes and leaves the agent running.
3. **The relaunch is the ⟳ restart's** (`relaunch.rs`, see
   `agent-pane-refresh.md`): end the old agent (SIGTERM for Claude, a typed
   `/quit` for Codex), wait for it to go, type the launch line, and call it
   back once the NEW harness is seen with its input drawn below the brief's
   file name. The line is `cd '<cwd>' && <login prefix><harness> '<read
   prompt>'`: both harnesses take a first prompt as an argument. The login
   prefix is the TARGET login against the shell's spawn account, so the
   account variable is assigned, removed (`env -u`) for a default login, or
   left alone. `jobStarted` covers the pane only now, not while the brief is
   written.
4. **The chip follows the new login** on a `back` finish
   (`handoffTargets`, remembered when the app asked; `runningOverride`), and
   the new session's own hooks confirm it. The cached resume session is
   dropped (`forgetResumeSession`): the next ⟳ must not resume the old
   conversation.
5. **The brief is deleted once the new session's first turn ends**
   (`PendingBrief` in the core, fed by the same hook reports; for a server
   pane the app's mod readings forwarded to zettyd count too). Claude reports
   `idle` as it STARTS (its SessionStart hook), before reading anything, so
   only an `idle` after a `running` counts there; Codex's first `idle` is its
   first turn ending. **A needs-you never counts**: the brief sits outside
   the project, so Claude may ask before reading it, and deleting on that
   question left nothing to read once it was allowed (release review,
   2026-11-20). The old session's events are ignored: its `ended`
   mid-relaunch, and anything carrying its session id. A brief nobody read
   is swept when the core opens and at the next handoff, after a day.

**Brief-only** (`zetty move`, `project-move.md`): the same steps 1 and 2,
then the agent quits and nothing starts; the brief stays for the move to
carry. The core's `HandoffMode.briefOnly`, zettyd's `Handoff { brief_only }`
(`zetty-rs handoff --brief-only`, `ServerMoves.briefOnlyRequest`). The app
asks with `writeBriefOnly(surfaceID:force:done:)`: its waiter
(`briefOnlyWaiters`) is paid from `agentJobFinished`, `written(path)` on a
`back` finish, with no sheet, and a `declined` (a turn in progress without
`force`) or a refusal answers at once.

## Gotchas

- **A core call never runs on main** (`AgentCore.call` throws there; it
  trapped until the final review found quit reaching it through the Codex
  stop, 2026-12-29). A path that must finish before main goes on uses
  `callWaiting`, which asks off main and waits (`codexStopper`). The
  handoff menu read the core's `Targets` on main and the app trapped on the
  first CLI handoff (isolated test app, 2026-12-29); the menu now reads
  `handoffTargetList`, filled off main when the core opens and refreshed
  each time the menu is built.
- **The CLI asks before it answers** (`runCLIAgentJob`, off main in
  `AppDelegate`'s socket-queue switch). Answering first said "handing off"
  with exit 0 for a pane whose box held a draft; the refusal then only
  reached a sheet in the app.
- **zettyd's mid-turn refusal is its `refused` error with a mid-turn
  text**: the restart's (`BusyPaneGate.agentMidTurn`) or the handoff's
  ("… pass --force to interrupt it and hand off", the core's
  `mid_turn_message`). The app reads either as the core's `declined`
  (`BusyPaneGate.isMidTurn`: the dialog, or the CLI's `--force` hint);
  matching only the restart's showed a gutter handoff an error.
- **Codex's quit line must reach it as a line, then an Enter.** The
  first Codex-to-Claude handoff left `/quit` unsent in Codex's box; see
  `agent-pane-refresh.md`. With the Enter sent on its own, Codex quit in
  about a second. Claude is not typed out of at all: it gets SIGTERM.
- **Target names**: none is the same login; `claude` / `codex` are that
  harness's default login and win over an account of the same name; anything
  else is an account, by handle (the core's `targets`, `<harness>-<id>`:
  `claude-devops`), its `claude-<account>` command name, its name or its id.
  An unknown one is an error listing the handles (the rule `--account`
  follows). The handle is built from the id, not the name, so the mod can
  list it from `zetty accounts --json` without Zetty's slug rule, and it
  survives a rename. The gutter menu passes handles and `/z-handoff`'s
  argument hint lists them (read at session start, so an account added
  later shows after the next Claude start).
- **The gutter button is in panes only.** A tile's header has the ⟳ but no
  hand-off yet.

## Verified

In an isolated test app on claude 2.1.302 and codex (2026-10-18): a CLI
handoff on the same login (the brief was written, Claude quit and a new
session came up on it about 45 s after the request, and told back what the
old one had been asked to remember), `/z-handoff codex` from the mod under
change (Codex read the brief and acted on it), Codex back to Claude (after
the quit-line fix), the brief deleted after the
first turn with hook events fed by hand, and refusals for a draft, an
unknown target, a shell pane and a cancel with nothing waiting. Glen drove
the gutter button and its menu by hand (2026-10-19). Not driven: a handoff
to a real second account (the test app has none).

Moved onto the core (2026-12-29), in the isolated test app on claude
2.1.3xx with the test panes' hook lines copied into the app's sink: a CLI
handoff of a zmx pane (covered, back, the new session up, the brief gone
4 s after its first turn), the same for a server pane through the app,
`/z-handoff` through the mod in a zmx pane, and `zetty-rs handoff` of a
server pane with the app quit (zettyd's `agent_job` started and `back`, the
brief deleted on the new session's simulated turn, the new session in the
pane when the app came back). Not driven: the gutter button (agent-desktop
had no Accessibility grant in that session).
