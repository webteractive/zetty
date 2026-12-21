#!/bin/sh
# Sets the server's version: [workspace.package] in Cargo.toml and our own
# crates' lines in Cargo.lock (the packages with no `source`), so
# `cargo build --locked` takes it. The server's version is the app's
# (Glen, 2026-12-21): scripts/release.sh runs this beside the Project.swift
# bump, and package-linux.sh --version runs it for a local release's tarballs.
#
# Usage: Server/scripts/set-version.sh X.Y.Z [SERVER_DIR]   (default: this script's Server/)
set -eu
die() { printf '%s\n' "set-version.sh: $*" >&2; exit 1; }

version=${1:-}
dir=${2:-$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)}
case "$version" in
  *[!0-9.]*|.*|*.|*..*|*.*.*.*|"") die "not a version: '$version' (X.Y.Z, digits only)" ;;
  *.*.*) ;;
  *) die "not a version: '$version' (X.Y.Z, digits only)" ;;
esac
toml="$dir/Cargo.toml"
lock="$dir/Cargo.lock"
[ -f "$toml" ] || die "no Cargo.toml in $dir"
[ -f "$lock" ] || die "no Cargo.lock in $dir"

tmp=$(mktemp "${TMPDIR:-/tmp}/set-version.XXXXXX")
trap 'rm -f "$tmp"' EXIT

# The first `version = ` line after [workspace.package].
awk -v v="$version" '
  /^\[/ { section = $0 }
  section == "[workspace.package]" && !done && /^version = "/ { print "version = \"" v "\""; done = 1; next }
  { print }
  END { if (!done) exit 3 }
' "$toml" > "$tmp" || die "no version under [workspace.package] in $toml"
cat "$tmp" > "$toml"

# A [[package]] block is ours when it has no `source` line; its version line
# is rewritten once the block ends (a blank line, or the end of the file).
awk -v v="$version" '
  function flush(   i) {
    for (i = 1; i <= n; i++) {
      if (!sourced && i == vline) print "version = \"" v "\""; else print buf[i]
    }
    if (!sourced && vline) changed++
    n = 0; sourced = 0; vline = 0
  }
  /^\[\[package\]\]$/ { flush(); inpkg = 1 }
  inpkg && /^source = / { sourced = 1 }
  inpkg && /^version = "/ && !vline { vline = n + 1 }
  /^$/ { flush(); inpkg = 0; print; next }
  { buf[++n] = $0 }
  END { flush(); if (!changed) exit 3 }
' "$lock" > "$tmp" || die "no workspace crate found in $lock"
cat "$tmp" > "$lock"
