---
paths:
    - "Sources/ZettyCore/Config/**"
    - "App/Sources/App/SettingsWindowController.swift"
commands:
    - "zetty reload"
triggers:
    - "adding, retiring or changing a config key"
    - "changing how the config file is parsed, applied or reloaded"
    - "custom ghostty directives or the per-surface command are silently dropped"
---

# Configuration (~/.config/zetty/config)

> Split out of `CLAUDE.md` / `AGENTS.md` (which stay under the agent context
> limit). This file is authoritative: edit it here, then run `hydra sync`.

Zetty reads `~/.config/zetty/config` (or `$XDG_CONFIG_HOME/zetty/config`),
seeded with a documented default on first launch. The config core
(`Server/crates/zetty-config`, Rust) parses, checks and writes it
(`app_config.rs`); the app holds its `AppConfig` and `AppDelegate` applies it.

- **`appearance = system | dark | light`** — `system` (default) follows macOS
  live (KVO on `NSApp.effectiveAppearance`); `dark`/`light` pin one axis.
- **`theme-dark` / `theme-light`** — the `ZColorScheme` for each axis (case-insensitive).
- **Every other `key = value` is a ghostty directive**, forwarded verbatim to
  libghostty via `TerminalConfiguration.withCustom` — so a user can paste an
  existing ghostty config straight in (no prefix; we do NOT read the external
  `~/.config/ghostty/config`). Ghostty defines none of the reserved keys, so no
  collision. Comments are **full-line only** (`#` at line start) so `#`-prefixed
  color values survive.
- **Ghostty validates all-or-nothing** — `TerminalController.prepareConfig`
  frees the WHOLE config if any key yields a diagnostic, so a single stray
  directive silently drops every custom setting *including the per-surface
  `command`*, which strands preserved sessions (panes launch plain shells).
  Two guards, both regression-tested: `is_reserved_but_unsupported`
  swallows Zetty's own keys this build lacks (the `zetty-` namespace — which
  **all new keys must use** — plus the grandfathered `notify-` one and
  `RETIRED_RESERVED_KEYS`; add a retired key there, don't just delete its
  `case`, since deleting it makes old configs *forward* the key rather than
  ignore it. They're recorded in `unsupported_keys` and dropped by `render`),
  and `SurfaceRegistry.pair(for:)` retries with a Zetty-only config when
  `setTerminalConfiguration` returns false, reporting via
  `onConfigurationRejected` → one-time alert. Real cause of a
  4-relaunch session-loss incident (`notify-poke` from a feature branch).
- **Precedence:** scheme theme → pasted ghostty directives (last wins). Pasted
  directives may override terminal colors; the app chrome stays scheme-driven.
- **Reload:** ⇧⌘, (also App menu + command palette) re-reads config and
  re-applies theme + terminal overrides to every live pane. Runtime scheme /
  appearance switches persist back to the file (the core's `set_values`).
- **Every config key has a control in Settings (⌘,)** — a new key ships with
  one in `SettingsWindowController` and in `SettingsControlKeys.shown`, or
  with its reason in `SettingsControlKeys.withoutControl` (today only
  `free-background-panes-after`, whose feature is disabled).
  `everyDescriptorHasASettingsControl` holds the list to the core's
  descriptors, and `set(_:_:)` refuses a key not in `shown`. Settings reads
  the app's snapshot and writes through the core (since slice 2's Task 15):
  a value with `set` (`set_values`, which writes nothing when it is
  unchanged), and the Keys and Ghostty editors' Apply, the prefix field and
  the editor back to System Default with `changeConfig`: the file as it is
  now, changed, its key lines checked by the key layer and its Ghostty lines
  by libghostty, then committed with the file's seq. The Ghostty editor's
  text is read by the core (`ghostty_lines`). Every applied or kept snapshot
  refreshes an open Settings window (`refreshShownSettings`).
- **Every config key has a descriptor in the core** too (2026-12-23;
  `descriptors.rs` since slice 2): its kind, group, default, and how
  `zetty config` reads, checks and writes it. The parser stays lenient for
  hand edits; the descriptor refuses what Settings could not have written
  (`ture`, an unknown scheme, an ssh host starting with `-`).
  `every_parsed_key_has_a_descriptor` reads the parser's `match` arms and
  fails on a key without one.
- **How the core reads a file the Swift parser read differently** (slice 2,
  P1–P5, approved 2026-12-30): a CRLF file reads line by line (Swift read it
  as one line, whose first key swallowed the rest); a non-finite number, or
  one whose seconds or width do not fit `i64` (`inf`, `1e300`), is unreadable,
  so a duration is off and a width keeps its default (the app used to trap on
  its next save); hex floats (`0x10`) are unreadable; every `prefix`/`bind`/
  `copy-bind` line is kept verbatim on a save, a bad one included (Settings
  and `zetty config` still refuse writing one); and `zetty config` prints
  numbers whole (`1000000000000000`, not `1e+15`).
- **The app reads, watches and writes the file through the config core**
  (zetty-config, since slice 2's Task 14; `AppDelegate+CoreConfig`). Launch
  reads it once on main (`configWaiting(.loadConfig)`), the core watches it
  and sends `configChanged`, which `applyConfigSnapshot` applies, and the
  app's own saves (scheme switcher, Sessions view, home path, sidebar) send
  `set_values` for the keys they changed. Any outside change the core
  finds is sent as `configChanged`, whether the watch, a `loadConfig` or a
  commit found it (a commit planned over it is stale). Snapshots reach
  main from several threads, so one older than the snapshot held is
  ignored, and a save's snapshot that differs from the app's config (an
  outside edit it was planned again over) is applied, not just kept
  (`ConfigSnapshotOrder`). The core is opened with this app's
  `configFile` and `appSupport` paths, never its own `$HOME` guess, so a test
  copy (`CFFIXED_USER_HOME`) never touches the account's file; panes get the
  same path as `ZETTY_CONFIG_FILE`. Without a core (it failed to open) the
  defaults apply and nothing is saved; the log says so. The Swift parser,
  editors and stores are gone (Task 16).
- **`zetty config` plans, checks and commits** (`AppDelegate+ConfigCommand`,
  `planAndCommit`): the core plans the edit against the file as it is now,
  the app puts the planned Ghostty lines to libghostty and key lines to the
  key layer, then commits with the plan's seq, planning once more if the
  file changed between. Then `applyConfigSnapshot` and `refresh()` on an
  open Settings window. A change to Ghostty lines is
  first loaded into a throwaway libghostty config (`GhosttyConfigCheck`, the
  C API: a `TerminalController` needs a resource bundle only the app has) and
  refused on any diagnostic, since one bad line drops every custom directive.
  `theme-dark` takes only dark schemes and `theme-light` only light ones, as
  Settings' popups do. `prefix`/`bind`/`copy-bind` and `ghostty.*` are refused
  while Settings' editor for them holds unapplied text (named: Keys or
  Terminal). It never shows a dialog: it runs inside the control socket's
  main-thread handler. A value with a line break of any kind is refused (it
  would write a second line, read back as a key of its own), and so is one
  the file would read back differently (`hibernate-after 0.5` is written
  `0`, which is off). Durations take the file's forms: `off`, `90`, `90s`,
  `15m`, `2h`. A failed write is an error, not "saved". A change to
  `zetty-sessions-view` or `zetty-tile-manager-view` moves an open one at
  once (`moveShownViews`), as the Settings control does. The rejected-Ghostty
  alert (`presentGhosttyConfigRejectedAlertOnce`) is a sheet on the terminal
  window (2026-12-23); as a `runModal` it held every `zetty` command until it
  was dismissed, which a hand edit libghostty rejects (`font-size = banana`)
  showed in the isolated test app.
- **`preserve-sessions = true|false`** (default true since 2026-11-13, when
  zmx started shipping inside the app; an existing `false` line is left
  alone) — panes run inside zmx sessions so they survive quit/relaunch. The reattach,
  scrollback-restore, scratch-pane deadlock, title persistence and restart-
  recovery rules are in `.hydra/rules/session-preservation.md` — read it before
  touching anything session-related.
- **`zetty-zmx-auto-migrate = true|false`** (default true; Settings →
  Sessions, "Move panes to the bundled zmx") — a pane whose session still
  runs an older zmx (after a Zetty update that bumped the bundled one) is
  moved onto the bundled zmx once it is idle, with its screen, directory and
  agent conversation. Read at each pass, so it needs no reload hook. `false`
  stops only the automatic pass: `zetty zmx migrate` still moves panes. The
  rules are in `session-preservation.md` → "The bundled zmx".
- **`zetty-server = true|false`** (default false; Settings → Sessions, "Run
  Zetty's own session server (preview)") — installs the bundled
  `Contents/Helpers/zettyd` as the user's LaunchAgent (`zettyd service
  install --bin-dir`), reinstalls it when the app's helpers moved, and
  removes it when turned off with `zetty-serve` and `zetty-remote-machines`
  off too (either keeps zettyd running for the Mac's one Zetty device, which
  then serves no session protocol); Settings shows `zettyd service status`.
  Applied at launch and on every reload (`ServerServiceRunner`, the decision
  in `ServerService`), each time after writing what zettyd serves its peers
  (`zettyd serving`: this key and `zetty-serve`). All three off with nothing
  installed, it runs nothing at all.
  While on, Project Settings shows **Server Panes**, which starts a
  project's new panes on the server, and **Server Project**, which switches
  the whole project over; every other pane still uses zmx. While on, it
  also points the installed `zetty` link at the bundled `zetty-rs` (7l),
  and Settings shows the holder's grants and the Mac's Zetty device, read
  only (signed in under Other Macs).
- **`zetty-server-ssh-hosts = a, me@b`** (default none; Settings →
  Sessions, "SSH servers", shown while `zetty-server` is on) — Zetty
  servers listed in the sidebar over SSH (7p). Parsing keeps only valid
  names (`SSHServerHost.usable`: trimmed, each once), so a bad entry is
  dropped rather than reaching ssh; the field shows what was kept. The server's rules are in
  `zetty-server.md` ("Server panes", "Switched projects", "The `zetty`
  command", "Reach").
