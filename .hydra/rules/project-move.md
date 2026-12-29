---
paths:
    - "Sources/ZettyCore/Move/**"
    - "App/Sources/App/AppDelegate+ProjectMove.swift"
    - "App/Sources/ZettyServer/ServerMoves.swift"
    - "Server/crates/zettyd/src/moves/**"
    - "Server/crates/zetty-model/src/moves.rs"
commands:
    - "zetty move"
triggers:
    - "moving a project to another Mac, or changing zetty move"
    - "a moved project lands wrong, overwrites work, or does not resume"
---

# Moving a project to another Mac (`zetty move`)

> This file is authoritative: edit it here, then run `hydra sync`. The spec is
> `docs/superpowers/specs/2026-12-28-move-work-between-macs-design.md`; the
> plan, `docs/superpowers/plans/2026-12-29-move-work-between-macs.md`.

Glen, 2026-12-28: "I'm working on project-a on my laptop and have to close it:
move the work to my other Mac, continue there, and move it back later." The
unit is the whole project (every tab and pane). The CLI is the primary surface
(agents drive it); the sidebar's "Move to ▸" runs the same request.

## The flow (`MoveFlow`, a pure step machine)

`Sources/ZettyCore/Move/MoveFlow.swift` decides; `AppDelegate+ProjectMove.swift`
carries each step out and reports how it went:

1. **check** (all of it before anything changes; `--dry-run` stops here):
   the project's refusals (`ProjectMove.refusal`: Home, scratch, clones, no
   folder), the asking agent's brief, busy agents without `--force`, zettyd's
   `MovePlan`, then the other Mac's app (`move-in --check`, with the plan's
   landing `path`: refused while its project there is awake with anything but
   a shell in front).
2. **wake**, if hibernated: its agents resume their compacted conversations,
   and the move waits (`ProjectMove.wakeWait`, 120 s) until each is back.
3. **briefs**: every agent pane but the asker's gets the core's brief-only
   handoff (`writeBriefOnly`, `~/.zetty/transfers/<pane>.md`; the agent quits
   to its shell, nothing starts). All at once, `ProjectMove.briefWait` (600 s).
4. **send**: `ServerMoves.send` → zettyd `MoveSend`, with the manifest
   (layout, briefs as text, name, color, icon, Space).
5. **move-in** on the target app, through `remote run`'s channel: it reads the
   landing (`GetMove`), opens or reuses the project at that folder
   (`openMoved`: tabs replaced, each agent typed its launch line as its shell
   starts, never through the startup-command prompt), and answers per pane.
   **Its panes are spawned in the background at once** (each tab's first
   pane, `spawnPanesInBackground`; a hibernated project's after its wake,
   via `then:`): a project that isn't in front otherwise spawns nothing until
   its row is clicked, and the "resumed" agent had not started (two-Mac run,
   2026-12-29). The landing's `files` counts files only, as the plan does.
6. **answer** the CLI, then **park**: hibernate without handoffs, marked
   `moved`. The answer comes first because the asking agent's pane is one of
   those parking ends.

Outcomes and exit codes: `moved` / `planned` / `resumed` 0; `refused` /
`failed` 1 (the source still holds the work); usage 2; `uncertain` 3 ("may
have moved; check <Mac>").

- **The project is marked `uncertain` before the send** (`MoveFlow`'s
  `.mark(.uncertain)`, with its briefs), so an app that quits or crashes
  mid-move opens again knowing it may be on the other Mac ("Resume Here").
  The row shows "Moving to …" while the move runs, from the CLI too
  (`projectsMoving`, set by the driver), which hides that mark until it
  stops (final review 2026-12-29). The CLI going away does not stop a move:
  zettyd finishes it and the app parks it. **The app going away does**, up
  to the landing: zettyd marks it gone when a progress or heartbeat post
  fails, and `send::run` stops before `MoveLand` (`APP_GONE`), dropping the
  link so the target discards its staging. Past the landing it finishes.
  Without this, an app quit mid-send left zettyd sending with nothing to
  park this copy or open the other, and "Resume Here" made the work live on
  both Macs (two-Mac run, 2026-12-29). The CLI that loses the app after
  asking for a move answers `uncertain`, exit 3 (`ControlCLI.noResponse`);
  a plan, a resume, or an app it never reached is a plain failure.
- **A failure after the briefs restarts the agents here** from their briefs
  (`launchLine` typed into the shell the brief left), the mark written
  before the send is cleared (`.clearMark`), and the project stays awake;
  only a restart that itself fails marks it `failed`. A brief declined as
  mid-turn makes `next` carry `--force`, never the command that just failed.
- **Uncertain is never restarted here**: two live copies of the work is the
  one thing to avoid. A send that went quiet (`MoveDropped`), zettyd's "no
  answer from … after the files were sent" or "the move landed on … but this
  Mac's record was not kept" (`MoveFlow.sendFailure`), or no answer from the
  target app (`RemoteCommandOutcome.mayHaveRun`) parks the project marked
  `uncertain` with its briefs kept (`ProjectMoveMark.briefs`).
- **`zetty move --resume <project>`** (and "Resume Here") restarts a failed
  or uncertain move's agents from the kept briefs and clears the mark; a
  `moved` mark is refused ("move it back from there").
- **An agent moving its own project** is mid-turn running the command, so
  nothing can be typed into it: its pane is the asker (`ZETTY_PANE`, else
  `ZETTY_SURFACE`) and it must pass `--brief <file>`. Without one the move is
  refused with the core's exact write prompt and the command to re-run. Its
  brief is kept as `move-<id>-asker.md` (0700 folder, 0600 file:
  `ProjectMove.keepBrief`) for a resume.
- **One move per project at a time** (the app's `movesUnderWay`, zettyd's
  `MoveLock`).

## Files: zettyd to zettyd

Files never ride the Other Macs link (it ends in the app): the source zettyd
dials the target's server (port 47392, as `Dial`), so **the target needs
`zetty-server` on as well as `zetty-serve`**. **zettyd is given the other
Zetty's tailnet address, never `--to`'s name** (`ProjectMove.serverPeer`,
`remote run`'s matching): the Mac's display name is also its own Tailscale
device, which `peers::find` matches first and `admit` refuses as "isn't a
Zetty". The isolated e2e named peers `zetty-two` directly, so only the
two-Mac run caught it (2026-12-29). `MovePlan` answers
`MovePlanned { plan }` for every failure, dial failures included, so a dry
run's refusal is its answer. **Every refusal that can be known up front is
the plan's**: a branch there this Mac lacks (`git_landing` against the
target's refs, with `has_ancestor`) and too little room (the send's size
plus 10% against the target's free space), so a real move never briefs its
agents only to be refused at the landing (final review 2026-12-29). Only
link or disk faults fail after that.

- **Where it lands**: the same path relative to the home folder; outside
  home, the same absolute path. A folder already there must be the same
  project (git: a shared root commit; files: a folder a move put there, per
  its record), else refused and untouched.
- **Modes**: `full` (no copy there: every file), `git` (a copy there: the
  source packs commits and uncommitted work into a bundle), `sync` (no git: a
  copy there that still matches what this Mac left; files it lacks deleted).
  All land through staging and a rename, all or nothing.
- **Glen's git rule** (2026-12-28), applied to the target's copy: other
  branch and clean → check out the source's branch; other branch and dirty →
  commit its changes on its own branch first; same branch and dirty → `git
  stash` (untracked included); diverged → refuse, naming the commits. Ignored
  files on the copy are never touched; a tracked file over an ignored one
  refuses, naming the paths. Zetty's own commits use the identity
  `Zetty <zetty@localhost>` via the environment, never config.
- **Every branch and tag lands, the source's branch at its head.** `git
  bundle` leaves out any ref whose tip the target already has (a new branch
  at a shared commit, `main` fast-forwarded to a tip another branch there
  holds), so `PackInfo.refs` carries the source's list and the landing sets
  them from it; the source's branch is always set to `pack.head`. Refs are
  read again after the save (the commit just moved one), and once the files
  have changed a ref that can't be set is reported (`not_updated`), never a
  failure halfway through (final review 2026-12-29).
- **What the landing did there reaches the outcome**: zettyd's summary
  (`landing`, `saved`, `not_updated`, `deleted`) becomes `sent.there`
  (`ProjectMove.landingNotes`), printed as `there: …` lines: "stashed as …",
  "committed on its branch as …", branches left, files a sync deleted.
  Skipped special files are named (`ProjectMove.notMoved`).
- **Records** (`<state>/moves/records/`, 0700, one file per key): what a Mac
  handed away (files: every path, size and fingerprint; git: HEAD, branch,
  worktree fingerprint). A `sync` move refuses when the copy changed since.
  The check is size and time (as rsync's), so a file edited back to what it
  was still counts: the refusal offers renaming or removing that copy, which
  the next move replaces with a full copy, never "put it back". Refusals the
  target writes are read on the source: they say "there", not "here"
  (two-Mac run, 2026-12-29).
- **Briefs on the target**: `~/.zetty/transfers/move-<id>-<tab>-<leaf>.md`;
  the stored manifest gives each agent its `brief_path` (`GetMove`).
- **The link, and compression over a relay** (2026-12-29). Two Macs whose
  router kept its devices apart (client isolation) reached each other only
  through Tailscale's DERP relay in hkg: moves ran at ~0.7 MB/s, and plain
  `scp` over the system Tailscale was no faster, so the relay, not zettyd,
  was the limit. Before every move and plan the source pings the target
  (`Transport::path`, the bridge's `zt_ping_json`, a disco ping, 5 s at
  most) and puts the result in the plan and summary as `link` (`LinkPath`:
  `direct`, `relay`, `latency_ms`); the app words it
  (`ProjectMove.linkNote`, `link: …` in the answer). The summary also
  carries `seconds` and `wire_bytes`, printed as time, MB/s and bytes on the
  wire. **Anything but a known-direct link asks for deflate**: `MoveIn`'s
  `deflate: true` (a flag, not a string: `Msg` stays under clippy's
  large-variant limit), which the target agrees to in its probe
  (`"deflate": true`); only then do both `Link`s call `deflating()`, and the
  summary says `"compress": "deflate"`.
  A target too old to know the field ignores it and gets plain frames, so
  mixed versions keep working. Compressed frames start with a flag byte
  (0 as is, 1 deflated); a chunk that would not shrink (images, archives,
  git's own packs) goes as is. Level 3 (`miniz_oxide`, pure Rust): 3.8× on
  source text at ~100 MB/s; level 6 gained 4% at half the speed. On a
  direct link nothing is compressed: there the CPU would be the limit.
  **The receiver inflates at most `min(left, CHUNK)` per frame**
  (`decompress_to_vec_with_limit`), so a peer can't send a decompression
  bomb; an unknown flag, an empty or oversized frame is refused
  (`a_frame_that_inflates_past_its_file_is_refused`).
- **A cut and a landing exclude each other** (`moves/link.rs`'s `Gate`): a
  move zettyd stops before landing lands nothing; once landing began it
  finishes.

## The app's side

- **Moves are answered off the control socket's serial queue**
  (`ControlSocketServer.moveRunner`, on its concurrent remote queue): an
  hour-long move there would stall every other CLI call. The runner replies
  first and may go on (parking).
- **Every wait on a move is an hour** (`ProjectMove.callLimit` =
  `MOVE_CALL_TIMEOUT`): the CLI's socket +30 s, zettyd's app call, zetty-rs,
  and `remote run`'s exchange (`ProjectMove.answerLimit`). A failed move's
  JSON reaches `zetty-rs` through `AppDone { failure, status }`.
- **A quiet move is not a dropped one**: dialing, packing and the landing
  there (fetch, a pre-commit hook, a stash) send nothing, so zettyd repeats
  the last `MoveProgress` every 15 s (`move_heartbeat`, one locked writer
  with the progress callback) and the app's 60 s silence limit
  (`ServerMoves.silence`) only trips on a real drop.
- **Parking is by identity** (`parkMoved`), not name: two projects may share
  one. **`move-in` checks again** that the project there is idle before
  `openMoved` replaces its panes: the check before the send may be minutes
  old.
- **`remote run <mac> move …` sends no asker**: a pane on this Mac means
  nothing there.
- **The sidebar**: "Move to ▸" lists the online Macs
  (`ProjectMove.moveMenu`); one not serving, or on a build without the
  `project-move` hello feature, shows disabled with what to do there. A busy
  agent's refusal offers "Interrupt and Move" (`--force`). The row tags
  "Moving to <Mac>…", "Moved to <Mac>", "May be on <Mac>" or "Move failed"
  (`ProjectMove.rowTag`; attention in yellow). Waking a moved project from
  the sidebar first shows `ProjectMove.wakeWarning`; the mark stays.
- `zetty status` shows a parked project `(moved to <Mac>)`; `--json` has
  `movedTo` and `movedAt`. The mark is the app's (`Project.moved`, saved
  with the workspace): zettyd's `GetStatus`, and so `zetty-rs status` with
  no app attached, does not carry it.

## Not done yet (deferred, 2026-12-29)

- Progress lines on the CLI's stderr and a status-bar meter: the socket
  answers once, so send progress reaches only the app log.
- A shell pane's last screen replayed on the target (`MoveScreen` is carried
  but not captured).
- Busy detection reads the status board; an agent that never fired a hook
  reads idle, and its brief-only may be declined mid-move (the move then
  fails, restarts the briefed agents here, and `next` adds `--force`). A
  draft in an agent's box is likewise found only at brief time.
