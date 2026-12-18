---
paths:
    - "Server/**"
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

Phase 1 is built: a standalone server beside today's app, which still uses
zmx and is untouched. Nothing ships to users yet; the app does not talk to it.
Not in phase 1: the workspace model, Tailscale/SSH reach, the app switching
over, the LaunchAgent, accounts and hooks, restoring sessions after a reboot.

## Shape

- `zetty-proto`: frames `[u32 BE length][u8 kind: 0 control JSON, 1 output,
  2 input][payload]`, at most 16 MiB; `Msg` (serde, `"type"` tag);
  `negotiate` (protocol 1, supported 1..=1); `valid_name`
  (`^[A-Za-z0-9._-]{1,64}$`, not `.`/`..`); `local` (socket and meta file
  names, the `sun_path` limit, the private-directory rule); `VERSION`.
- `zetty-holder`: one process per session. The pty, the program's process
  group and a libghostty-vt terminal (10,000 lines of scrollback, and a
  10 MB memory cap, Ghostty's own default: libghostty's default byte cap is
  one page, about 1,000 short lines), served on
  `<holders>/<name>.sock` beside `<name>.json`. One thread, `poll`, nothing
  blocks. Clients get the screen so far on attach, then the stream.
- `zettyd`: the supervisor. Spawns holders, finds them again on start (asks
  each for Info, 1 s including the hello), answers
  List / Create / Resolve / `To { name, msg }` (Info, Capture, Kill passed to
  that holder).
- `zetty-cli` (binary `zetty-rs`, to become `zetty` at the switch-over).

## Rules that matter

- **A supervisor restart never touches a session.** Holders are their own
  processes; `attach` talks to the holder directly. Tested by
  `an_attach_keeps_working_while_the_supervisor_restarts`.
- **No answer is not proof a holder is gone.** A holder may be stopped, busy
  or newer. The scan sweeps a holder's files only when its pid is dead (or
  there is no meta file and nothing listens); one that does not answer stays
  listed from its meta file. A `To` call that fails returns Internal and
  keeps the session while its holder lives. Tested by
  `a_stopped_holder_survives_a_supervisor_restart` and
  `a_holder_that_is_slow_to_answer_is_not_forgotten`.
- **macOS privacy grants reach pane programs** because each holder is spawned
  with `responsibility_spawnattrs_setdisclaim`: the holder, and every program
  in its session, is its own responsible process. `posix_spawn` also sets
  SETSID, CLOEXEC_DEFAULT (macOS), and every signal to its default: the
  supervisor ignores SIGCHLD (so exited holders are never zombies), and a
  holder that inherited that would lose its own child's exit status.
- **Nothing in a holder blocks.** Input waits in a queue (8 MiB; past it the
  holder stops reading clients and drops query replies). A client more than
  8 MiB behind on output is disconnected; a snapshot or capture it asked for
  does not count against that until sent (the snapshot goes out in 1 MiB
  frames, a capture too big for one frame is an error). A program that
  floods terminal queries and never reads the answers cannot hang it. The
  meta file is renamed into place without a flush to disk: a flush per
  resize stalled the loop. A terminal that hung up (the program closed its
  tty but runs on) leaves the poll set: Linux reports POLLHUP whatever was
  asked for, and the holder spun at 100% CPU.
- **Frames that arrived before a client went away still count**, whether the
  close shows as end of file or, on Linux, as ECONNRESET (a socket closed
  with a reply still unread in it).
- **The terminal answers queries only while no client is attached**; an
  attached client's own terminal answers instead.
- **Kill** is SIGHUP to every process in the program's session (an
  interactive shell gives each job its own group), then SIGKILL to all of
  them 3 s later, or as soon as the program exits. When the program exits on
  its own the holder SIGHUPs what is left of its group only, tells clients
  `Exited`, and removes its two files.
- **Directories are private.** Server and holders directories are 0700 and
  the user's own; one others can write to is refused, one that is only
  readable is tightened. Connections from another uid are turned away.
- **Socket paths must fit `sun_path`** (103 bytes macOS, 107 Linux), checked
  for a 64-character name before anything is created. That is why the
  runtime directory is `/tmp/zetty-<uid>` on macOS, not Application Support
  (which the spec keeps for saved state), and `$XDG_RUNTIME_DIR/zetty` on
  Linux. `ZETTY_SERVER_DIR` overrides it; tests use short dirs under `/tmp`.
- **No detach key.** Every byte, Ctrl+\ included, goes to the program
  (zmx's Ctrl+\ problem).
- **`send --enter` is two writes**, the `\r` 50 ms after the text (the lesson
  in `agent-pane-refresh.md`).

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

See DEVELOPMENT.md → "Zetty server (Rust)". `cargo test` in `Server/` runs
everything; the zettyd and CLI tests start real supervisors and holders.
CI: `.github/workflows/server.yml` (macOS and Ubuntu, plus cargo-deny).
