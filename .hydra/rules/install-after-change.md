---
commands:
    - "ditto "
    - "release.sh --local"
    - "open -a /Applications/zetty.app"
    - "zetty quit"
triggers:
    - "finishing a committed feature, fix or dependency bump"
    - "installing a build into /Applications/zetty.app"
    - "cutting a local release to run"
---

# Installing after a change

> Split out of `CLAUDE.md` / `AGENTS.md` (which stay under the agent context
> limit). This file is authoritative: edit it here, then run `hydra sync`.

**Every feature, fix or dependency bump ends with the running app on a local
release of the new commit** (Glen, 2026-12-24: "commit all then local
release"; no public release until he is satisfied). Verifying BEFORE the
commit is not this: that runs in a temporary isolated copy beside Glen's app
(`.hydra/rules/isolated-test-app.md`), never by quitting or replacing
`/Applications/zetty.app`. Glen runs `/Applications/zetty.app`, so work that
never reached it is work he cannot see — a feature reported as "not there"
when it was built but never installed is what put this rule here. Do it
automatically after the commit; do not ask first.

```sh
# 1. Cut it from the commit (release.sh refuses a dirty tree). The notes say,
#    in the release-notes voice, what changed since the previous local release.
scripts/release.sh --local --notes <notes.md> --linux <dist> patch --yes
# 2. Stage the app from the DMG it kept, outside /Applications and ~/Downloads
hdiutil attach -nobrowse -readonly -mountpoint <mnt> ~/.zetty/local-releases/<version>/Zetty-<version>.dmg
ditto <mnt>/zetty.app ~/.zetty-stage/zetty.app && hdiutil detach <mnt>
# 3. One detached script (nohup, with a log): zetty quit, wait until
#    `pgrep -x zetty` finds nothing, Finder's move with replacing, open
osascript -e 'tell application "Finder" to move (POSIX file "<home>/.zetty-stage/zetty.app" as alias) to (POSIX file "/Applications" as alias) with replacing'
# 4. Check the installed copy
codesign --verify --deep --strict /Applications/zetty.app && spctl -a -t exec /Applications/zetty.app
zetty version    # the new version, and the commit with a `*` (the bump is uncommitted)
```

- **`patch` counts from the newest local release** (`releasing.md`), so each
  cut is a version the updaters on the VM and the other Mac take as new.
- **`--linux`: the server tarballs of that version**, built in the Lima VM
  with `Server/scripts/package-linux.sh --version <version>` (both
  architectures) from the same commit and copied out with `limactl copy`.
  The newest `release.json` is what `zettyd update` reads, so a cut without
  them leaves the feed with no server.
- **Developer ID signed and notarized** (`package.sh`): macOS keeps Zetty's
  grants and the Keychain item for the Tailscale sign-in. A plain
  `xcodebuild` is ad-hoc signed, a new app to macOS each time.
- **Swap the whole bundle, never `ditto` over the installed one.** `ditto`
  merges, so files the new build dropped stay behind and break the seal (a
  Debug build's `zetty.debug.dylib` would, under a Release build). Finder's
  move replaces it in one call; `rm` then `mv` fails once the app has quit,
  the orphaned shell losing App Management rights, after the `rm` already
  ran (the global releases rule, 2026-11-23). Never `rm -rf` the running
  bundle either: `ZettyGhostty.framework` is lazy-loaded, so the live process
  dies with a `DYLD library missing` SIGABRT — a self-inflicted install race,
  not a defect in the new build.
- **If the quit times out, leave `/Applications` untouched**, relaunch the
  old copy and report it.
- **Before `zetty quit`, confirm this session's own surface is in
  `zetty status`** (`${ZMX_SESSION#zetty-}`). The startup reap kills every
  `zetty-*` session no restored surface owns, so an untracked one is killed on
  relaunch — taking the agent doing the install with it. Quitting ends the
  pane's shell, so steps typed after it never run: hence the detached script.
- **Restarting is part of it.** The live process keeps executing the OLD
  in-memory code until it is relaunched, so an install without a restart looks
  exactly like an install that did not happen. `preserve-sessions` reattaches
  the workspace, so the restart is cheap.
- **A dependency bump counts as a change.** `swift test` covers only the pure
  `ZettyCore` target and never links libghostty, so a bump that compiles is
  still unverified — the installed app being exercised is the verification.
- **Before 2026-12-24** a signed Debug build (`scripts/build.sh`) was
  `ditto`ed in place after each commit; `scripts/build.sh` is still how the
  isolated test copy is built.
