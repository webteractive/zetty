#!/bin/sh
# Build libghostty-vt, the terminal engine the session holder links, from
# Ghostty's official vt-1.1.0 release, and install it into Server/.ghostty
# (GHOSTTY_DIR in .cargo/config.toml). Cargo then fetches and builds nothing
# itself. A no-op once that release is installed.
#
# With an architecture (arm64 or x86_64) it cross-builds for that macOS
# architecture into Server/.ghostty-<arch> instead, for the app's universal
# build (scripts/build-server.sh), and leaves Server/.ghostty alone; with
# x86_64-linux or aarch64-linux, for that Linux into .ghostty-<arch>-linux
# (package-linux.sh's cross build).
# With --check first, it builds nothing: exit 0 when the library is
# installed or could be built here, else one error line naming what to
# install (package.sh --preflight, before a release bumps anything).
#
# Needs Zig 0.17 (mise.toml): Zig 0.15.2 cannot link against the macOS 26.4
# SDK (ziglang/zig#31669), which is what the crates.io release of
# libghostty-vt (0.2.2) needs.
set -eu
TAG=vt-1.1.0
COMMIT=58deb5fb92503433c9da25047f9e7932b0ef1a2c
REPO=https://github.com/ghostty-org/ghostty.git
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT/.ghostty-src"
PREFIX="$ROOT/.ghostty"
TARGET_FLAG=
CHECK=
if [ "${1:-}" = --check ]; then CHECK=1; shift; fi
case "${1:-}" in
    "") ;;
    arm64) PREFIX="$ROOT/.ghostty-arm64"; TARGET_FLAG=-Dtarget=aarch64-macos ;;
    x86_64) PREFIX="$ROOT/.ghostty-x86_64"; TARGET_FLAG=-Dtarget=x86_64-macos ;;
    x86_64-linux) PREFIX="$ROOT/.ghostty-x86_64-linux"; TARGET_FLAG=-Dtarget=x86_64-linux-gnu ;;
    aarch64-linux) PREFIX="$ROOT/.ghostty-aarch64-linux"; TARGET_FLAG=-Dtarget=aarch64-linux-gnu ;;
    *) echo "error: fetch-ghostty.sh builds for arm64, x86_64, x86_64-linux or aarch64-linux, not $1" >&2; exit 1 ;;
esac

if [ -f "$PREFIX/.ghostty-commit" ] && [ "$(cat "$PREFIX/.ghostty-commit")" = "$COMMIT" ]; then
    exit 0
fi

# The Zig mise.toml pins, never another one on PATH: Homebrew's 0.16 fails
# inside Ghostty's build script with a Zig backtrace.
ZIG_WANT=$(sed -n 's/^zig *= *"\(.*\)"/\1/p' "$ROOT/mise.toml")
ZIG=$(cd "$ROOT" && mise which zig 2>/dev/null || command -v zig || true)
ZIG_GOT=$([ -n "$ZIG" ] && "$ZIG" version 2>/dev/null || true)
if [ "$ZIG_GOT" != "$ZIG_WANT" ]; then
    echo "error: Zig $ZIG_WANT is needed to build libghostty-vt${ZIG_GOT:+ (found $ZIG_GOT)}: cd Server && mise install" >&2
    exit 1
fi
command -v git >/dev/null || { echo "error: git is needed to fetch Ghostty" >&2; exit 1; }
[ -z "$CHECK" ] || exit 0
if [ ! -f "$SRC/.ghostty-commit" ] || [ "$(cat "$SRC/.ghostty-commit")" != "$COMMIT" ]; then
    rm -rf "$SRC"
    git clone --quiet --filter=blob:none --no-checkout "$REPO" "$SRC"
    git -C "$SRC" checkout --quiet "$COMMIT"
    printf '%s\n' "$COMMIT" > "$SRC/.ghostty-commit"
fi
[ "$(git -C "$SRC" rev-parse "$TAG^{commit}" 2>/dev/null || git -C "$SRC" rev-parse HEAD)" = "$COMMIT" ]

rm -rf "$PREFIX"
# Baseline CPU: the library may run on older CPUs than this build host.
(cd "$SRC" && "$ZIG" build -Demit-lib-vt=true -Doptimize=ReleaseFast -Dcpu=baseline \
    -Demit-xcframework=false -Dapp-runtime=none $TARGET_FLAG --prefix "$PREFIX")
printf '%s\n' "$COMMIT" > "$PREFIX/.ghostty-commit"
echo "libghostty-vt $TAG installed in $PREFIX"
