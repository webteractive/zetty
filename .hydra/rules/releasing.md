---
paths:
    - "scripts/release.sh"
    - "scripts/package.sh"
    - "Sources/ZettyCore/Update/**"
    - "App/Sources/App/UpdateChecker.swift"
    - "App/Sources/App/UpdateInstaller.swift"
commands:
    - "scripts/release.sh"
    - "scripts/package.sh"
triggers:
    - "cutting a release or writing its notes"
    - "changing packaging, signing, notarization or the self-updater"
---

# Releasing: scripts/release.sh, signing, the self-update swap

> Split out of `CLAUDE.md` / `AGENTS.md` (which stay under the agent context
> limit). This file is authoritative: edit it here, then run `hydra sync`.

```sh
scripts/release.sh --notes notes.md --review review.md patch   # or minor | major | X.Y.Z
```

The script is the whole process: preflight (clean tree, on `main`, up to date,
`gh` authed, tag free) → `swift test` → bump → commit → push → package → verify
→ tag → GitHub release with both assets. `--dry-run` prints the plan and
changes nothing; it refuses to run without a notes file. Afterwards it prints
the `ditto` line to refresh `/Applications` (Glen runs that copy, so it should
match the release — verify `ZettyBuildCommit` against HEAD).

**A generic release skill/tool WILL silently produce a broken release here.**
Zetty is a distributed macOS app, and the two failure modes are quiet:

- **The version lives in `Project.swift`** (`CFBundleShortVersionString`), not in
  a package manifest. A tool that looks for `composer.json`/`Cargo.toml` finds
  nothing to bump and ships a DMG stamped with the *previous* version — and
  since the update check gates on `SemVer.isNewer(latest:than:)`, the release is
  never offered.
- **The release must carry `Zetty-<version>.dmg` AND its `.sha256` sidecar**
  (`scripts/package.sh` writes both). `UpdateAssets.select` pairs them by name
  suffix and `UpdateChecker.isInstallable` requires *both*, with
  `UpdateChecksum.verify` checking the download — so a release missing either
  asset silently loses in-app updating and drops users back to a manual
  download. Artifact detection keyed to `Cargo.toml`/`go.mod`/`package.json`
  `bin` matches none of this and skips the upload *without warning* — the exact
  trap that motivated the script.

Other conventions the script encodes: the annotated tag lands on the
`chore(release): vX.Y.Z` commit (not on whatever HEAD happens to be), and the
tag/commit use `v`-prefixed SemVer. Notes are never generated from the commit
log — see Release notes below.

**The self-update swap must never delete the target before the replacement is
verified.** A field crash on 0.1.40 was a `/Applications/zetty.app` whose
`MacOS/zetty` was present but whose `ZettyGhostty.framework` was simply absent —
dyld rejects that before `main` runs, so nothing inside the app can detect or
repair it, and the user's only route back is a manual DMG reinstall. The shipped
DMG was verified complete, so the bundle lost the framework *after* install; the
one mechanism Zetty owns is the swap helper, which used to `rm -rf` the target
and then `ditto`, leaving whatever the copy managed to write if it was cut short
(a restart, a full disk). `SelfUpdateScript` now checks the staged bundle
against `requiredBundlePaths` before touching the target, moves the old bundle
to `<target>.zetty-previous` instead of deleting it, verifies the copy, and
restores the old bundle if anything failed — and every path still relaunches, so
a failed update leaves a working app rather than nothing.
`UpdateInstaller.mountAndCopy` runs the same completeness check on the bundle it
stages out of the DMG, while the app is still alive and the failure can surface
as an error instead of a silent rollback.

Signing: `scripts/package.sh` signs Release builds with the **Developer ID**
in the login keychain (hardened runtime, `--timestamp`, the app with
`App/Zetty.entitlements`, the zmx helper, `zettyd` and `zetty-rs` with none,
`zetty-holder` with the app's entitlements, since macOS charges a
disclaimed pane program to the holder; it then refuses any helper left
without a secure timestamp, and checks every helper is universal),
notarizes and staples the app, THEN builds, signs, notarizes and staples the
DMG, and checks both with `spctl`. Order matters three ways: nested code
(`ZettyGhostty.framework`, `ZettyServer.framework`, the bundled
`Contents/Helpers/zmx` with identifier `co.webteractive.zetty.zmx`, and
`zettyd` / `zetty-holder` / `zetty-rs` with `co.webteractive.zetty.server` /
`.session` / `.cli`) is signed before the app whose seal
covers it; the
app is stapled before the DMG is made, so the copy dragged out — and the copy
the self-updater lifts out — carries its own ticket; and the `.sha256` sidecar
is written last, because stapling rewrites the DMG. `notarytool` exits 0 on an
`Invalid` verdict, so the script reads the status from its JSON and prints
Apple's log on rejection. No secret lives in the repo: notarytool uses the
`notary` keychain profile (`ZETTY_NOTARY_PROFILE` / `ZETTY_SIGN_IDENTITY`
override). `release.sh` runs `package.sh --preflight` before its bump, so a
missing certificate or profile stops it before it pushes; `--adhoc` packages
an un-notarized build for a machine without the certificate — never ship it.
Releases up to 0.1.52 were ad-hoc signed. **Entitlements (2026-11-14):** under the hardened runtime, macOS refuses a
program in a pane (which it charges to Zetty) Apple Events, the microphone,
the camera, Contacts, Calendars, Location and Photos without asking unless
Zetty holds the matching entitlement; tccd logged "requires entitlement …
but it is missing" for `osascript`, a dictation tool and agents from 0.1.53
on. `App/Zetty.entitlements` carries those seven (as Ghostty's does), the
Info.plist has a usage string for each, and both signing paths use it
(Xcode through `entitlements:` in `Project.swift`, `package.sh` with
`--entitlements`). Entitlements don't change the designated requirement, so
existing grants and the Keychain "Always Allow" stay. The identity lookup lives in
`scripts/signing-identity.sh`, shared with `scripts/build.sh`, which signs
everyday and test builds with the same Developer ID (hardened runtime, no
`get-task-allow`, no timestamp, not notarized). They therefore carry a
release's designated requirement, so macOS keeps Zetty's privacy grants and
Keychain access across builds; without the certificate they fall back to
ad-hoc and say so.

## Pre-release review (required, 2026-11-13)

Glen: "Fix all bugs or look for bugs and fix and ensure every release is free
from it." Every release is preceded by a bug sweep and a security review of
everything since the last tag, and `scripts/release.sh` refuses to run
without the record (`--review <file>`).

1. **Range:** `git log --oneline $(git describe --tags --abbrev=0)..HEAD`.
2. **Bug sweep:** fresh, read-only reviewers on the most capable model, one
   per area the range touches (split by feature, not by file), each briefed
   with the area's rule file and the failure modes the tests don't exercise:
   hangs and main-thread blocking, races, crashes, data loss on upgrade,
   untrusted input reaching a pane or a command line, and what an existing
   user's state looks like after updating. They report concrete findings
   with a failure scenario; a finding is fixed with a test that failed first
   wherever one can be written.
3. **Security review:** the `security-review` skill on the same range
   (global rule `release-security-review.md`). Only Glen accepts a finding
   unfixed. It includes the Go modules linked into the app: in
   `Bridge/tailnet`, `go mod verify` and
   `go run golang.org/x/vuln/cmd/govulncheck@v1.9.0 ./...`. A vulnerability
   it says Zetty's code reaches is a finding (fix it with a `go get` of the
   fixed version, then regenerate the notices, `third-party-notices.md`); one
   only in modules required but never called goes in the record. The
   v0.1.62 review missed this until asked: Tailscale v1.104.7 pinned
   `klauspost/compress` v1.20.0, whose decoders panic on two-block frames
   (GO-2026-6865), and a Go panic ends the whole app.
4. **Regression checks** that tests can't cover, in the isolated test app:
   turning the Claude mod off and reloading, then opening a tab (the
   environment crash, `surfaces-and-memory.md`); a session started by the
   previous zmx pin still attaching, reading back and ending
   (`session-preservation.md`); a hibernate and a `quit --kill-sessions`
   returning promptly. When the range touches Other Macs
   (`App/Sources/App/Remote/**`, `Sources/ZettyCore/Remote/**`,
   `Bridge/tailnet/**`), `scripts/remote-e2e.sh` against the other Mac with
   0 failed: 85cc88c changed how a remote project is returned to without it,
   and its "coming back" check caught the reconnect only at the next run.
5. **The record**, a file outside the repo like the notes, with:
   - `Reviewed: <last tag>..<HEAD short sha>`: exactly the range released, so
     a commit after the review sends it back;
   - each finding and what happened to it;
   - one `Unresolved:` line: `Unresolved: none`, or `Unresolved: accepted by
     Glen …`.

   `release.sh` compares the recorded commit by what it resolves to (a short
   sha's length differs between clones) and ignores CRs and trailing blanks.

`swift test` (which release.sh runs) also carries source guards
(`ReleaseGuardTests`) for bug classes that shipped once: process-environment
changes after the first pane, listing zmx with `--short`, and a tailnet
address (the 100.64/10 range) in any tracked `.md`, `.sh` or `.txt` file (it
reads `git ls-files`, so a new folder is covered). Add a guard
there when a bug class can be caught by reading the source.

## Release notes

**Every release ships human-written notes.** When cutting a release, add a
note to the GitHub release body summarizing the updates and new features it
introduces — a short, user-facing "What's new" list, not just the
auto-generated "Full Changelog" link. Group by feature/fix and phrase it for
users, mirroring the same changes documented in `README.md`.

**The server's Linux tarballs are not released yet.** Once the switch-over
to Zetty's own server ships, each release attaches
`zetty-server-<version>-linux-{x86_64,aarch64}.tar.gz` (built on Linux by
`Server/scripts/package-linux.sh`, the other arch with `x86_64`/`aarch64`
as a cross build) with their lines in the release's
`SHA256SUMS`, which `zettyd update` checks before it changes anything.
**The server's version is the app's** (Glen, 2026-12-21): `[workspace.package]`
in `Server/Cargo.toml` always equals `Project.swift`'s version
(`theServerMovesWithTheAppsVersion`). `release.sh` sets both, the server's
through `Server/scripts/set-version.sh X.Y.Z` (Cargo.toml and our six
crates' lines in Cargo.lock, so `--locked` builds take it), and commits
`Project.swift`, `Server/Cargo.toml` and `Server/Cargo.lock` together. So
every release reaches the boxes: `install.sh` leaves an install of the same
version as it is and `zettyd update` answers "already at", which is why a
server version that stood still once reached no test box (the 0.1.1 dev
builds, 2026-12-21, before this ruling). `zetty-server.md` has the layout.

## Local release (`release.sh --local`, 2026-12-20)

A release-ready build kept off GitHub, to test on the VM, beam and the
other Mac before a real release (Glen's ruling). `scripts/release.sh
--local --notes <file> [--linux <dir>] patch` runs what a release runs, the
test gate, the bump and `package.sh` (signed and notarized), but commits,
tags, pushes and publishes nothing, and puts `Project.swift` back and
regenerates the project from it (a trap, so a failure does too: the
generated Info.plists are untracked, and without it every later build said
it was the version cut locally; `aLocalReleasePutsTheGeneratedProjectBackToo`). It needs no `--review`: the real release of the
same commits still does. The build stamp reads `<sha>*`, the bump being
uncommitted.

- **It is what Glen runs (2026-12-24).** Until he says he is satisfied there
  is no public release; every change is committed and then cut as a local
  release, and that build is the one in `/Applications`
  (`install-after-change.md`). It still refuses a dirty tree: the stamp
  names a commit, and the trap's `git checkout` of the version files would
  throw away edits in them (`aLocalReleaseStillRefusesADirtyWorkingTree`).
- **A bump level counts from the newest local release** when the root's
  `release.json` is ahead of `Project.swift`, which keeps the public version
  since the bump is never committed: otherwise every cut after the first was
  the same version, which no updater takes as new
  (`aLocalPatchCountsFromTheNewestLocalRelease`). An explicit `X.Y.Z` is
  taken as given.

- Its files go to `$ZETTY_LOCAL_RELEASES` (default
  `~/.zetty/local-releases`)`/<version>/`: the DMG, its `.sha256`,
  `notes.md`, the server tarballs and `SHA256SUMS` with `--linux <dir>`,
  and a GitHub-shaped `release.json`. The root's `release.json` is the
  newest. **Only the tarballs `SHA256SUMS` lists ship**, each checked
  against its sum (`scripts/local-release-assets.sh`): package-linux.sh
  never empties `dist/`, and an earlier version's tarball beside the new
  one sorted first, so `zettyd update` took it. **Each must be the
  release's version**: the bump is not committed, so build them with
  `Server/scripts/package-linux.sh --version <the release's version>`,
  which sets it for the build and puts `Cargo.toml` and `Cargo.lock` back.
- `scripts/serve-local-releases.sh start` (which `--local` runs) shares the
  root on the tailnet only: Tailscale's macOS app cannot serve a folder (its
  sandbox, "Path serving is not supported on macOS"), so a Python file
  server on 127.0.0.1:8473 (`ZETTY_LOCAL_RELEASES_PORT`) holds it and
  `tailscale serve --bg --https=443 --set-path /zetty-releases` proxies to
  it (the mount path is stripped). It lasts until `stop` or a restart of the
  Mac; `start` brings it back, `status` prints the feed. Glen's other serve
  config (another port) is left alone.
- The file server's pidfile and log live beside the root
  (`<root>.serve/pid`, `log`), never in it: the listing shows everything in
  the root.
- The pidfile counts only while its process is still `http.server <port>`
  (after a restart the pid may be anyone's, and `stop` would kill it), and
  `start` refuses when `:443` has Funnel on, which would put the releases
  on the internet. Both are in `LocalReleaseScriptTests`, against a
  stand-in `tailscale` on `PATH`.
- **Updating from it:** both updaters read `ZETTY_UPDATE_URL` (https only
  in the app, `UpdateFeed`): `ZETTY_UPDATE_URL=<feed>
  <zetty.app>/Contents/MacOS/zetty` for the app, or `open -a <zetty.app>
  --env ZETTY_UPDATE_URL=<feed>` only with no other Zetty running (Launch
  Services may hand it to the running copy, without the variable), and
  `ZETTY_UPDATE_URL=<feed> zettyd update` for a server. The app's
  install-and-relaunch is not tried in the isolated test copy: the
  relaunch leaves its sandbox. The
  links in `release.json` carry this Mac's tailnet name: never copy one
  into a tracked file.
