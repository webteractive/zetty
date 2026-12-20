#!/bin/bash
# Builds Zetty's session server (Server/) for the app: zettyd, zetty-holder, zetty-rs
# and the zetty-client static library, for the given architectures (Xcode's
# $ARCHS, e.g. "arm64" or "arm64 x86_64"), into Derived/server, plus the
# client's header and a module map for Swift (module ZettyClientC).
# Skips the build when the sources and architectures haven't changed.
# Needs Rust (rustup), Go (zettyd links its Tailscale node, Bridge/tailnet,
# through the tailnet feature) and, for an architecture other than this
# Mac's, the Rust target and Zig (mise) to cross-build libghostty-vt
# (DEVELOPMENT.md).
# With --check first, it builds nothing and says what is missing, if
# anything (package.sh --preflight runs it before a release bumps).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT/Server"
OUT="$ROOT/Derived/server"
CHECK=
if [ "${1:-}" = --check ]; then CHECK=1; shift; fi
ARCHS_LIST="${*:-$(uname -m)}"
HOST_ARCH="$(uname -m)"

# Xcode runs build phases without the login PATH. Go's own installer puts
# it in /usr/local/go/bin, which build-tailnet-bridge.sh looks in too.
PATH="$HOME/.cargo/bin:$HOME/.local/share/mise/shims:/opt/homebrew/bin:/usr/local/bin:$PATH:/usr/local/go/bin"
export PATH
die() { echo "error: $*" >&2; exit 1; }
command -v cargo >/dev/null || die "Rust is needed to build Zetty's server (https://rustup.rs)"
command -v go >/dev/null || die "Go is needed to build Zetty's server's Tailscale node (brew install go)"

triple() {
  case "$1" in
    arm64) echo aarch64-apple-darwin ;;
    x86_64) echo x86_64-apple-darwin ;;
    *) die "no Rust target for the architecture $1" ;;
  esac
}
for arch in $ARCHS_LIST; do triple "$arch" >/dev/null; done

STAMP_INPUT="$(cd "$SRC" && { cat "$ROOT/scripts/build-server.sh" Cargo.toml Cargo.lock .cargo/config.toml scripts/fetch-ghostty.sh; \
  find crates -type f \( -name '*.rs' -o -name '*.toml' -o -name '*.h' -o -name '*.c' \) -not -path '*/tests/*' | sort | xargs cat; \
  find ../Bridge/tailnet -type f \( -name '*.go' -o -name 'go.mod' -o -name 'go.sum' -o -name '*.h' \) -not -name '*_test.go' | sort | xargs cat; } \
  | shasum -a 256 | cut -d' ' -f1) $ARCHS_LIST $(cd "$SRC" && rustc -V) $(go version)"
if [ -z "$CHECK" ] && [ -f "$OUT/stamp" ] && [ "$(cat "$OUT/stamp")" = "$STAMP_INPUT" ] \
  && [ -f "$OUT/zettyd" ] && [ -f "$OUT/zetty-holder" ] && [ -f "$OUT/zetty-rs" ] && [ -f "$OUT/libzetty_client.a" ]; then
  echo "server: up to date"
  exit 0
fi

INSTALLED="$(cd "$SRC" && rustup target list --installed 2>/dev/null || true)"
for arch in $ARCHS_LIST; do
  t="$(triple "$arch")"
  printf '%s\n' "$INSTALLED" | grep -qx "$t" || die "run rustup target add $t in Server/"
done
if [ -n "$CHECK" ]; then
  for arch in $ARCHS_LIST; do
    if [ "$arch" = "$HOST_ARCH" ]; then
      "$SRC/scripts/fetch-ghostty.sh" --check
    else
      "$SRC/scripts/fetch-ghostty.sh" --check "$arch"
    fi
  done
  echo "server: can build for $ARCHS_LIST"
  exit 0
fi

# Xcode's environment would leak into cargo's C builds; keep the deployment
# target the app's.
unset SDKROOT LD CC CXX
export MACOSX_DEPLOYMENT_TARGET=14.0

mkdir -p "$OUT"
DAEMONS=() HOLDERS=() CLIS=() LIBS=()
for arch in $ARCHS_LIST; do
  t="$(triple "$arch")"
  if [ "$arch" = "$HOST_ARCH" ]; then
    "$SRC/scripts/fetch-ghostty.sh"
    ghostty="$SRC/.ghostty"
  else
    "$SRC/scripts/fetch-ghostty.sh" "$arch"
    ghostty="$SRC/.ghostty-$arch"
  fi
  # Two builds: cargo unifies features across one, and zetty-cli links
  # zettyd's library, so a shared build would put the server's Tailscale
  # bridge in zetty-rs, where it would take over the app's own node. Only
  # zettyd gets it. (zetty-client depends on zetty-proto alone.)
  (cd "$SRC" && GHOSTTY_DIR="$ghostty" cargo build -q --release --locked \
    -p zetty-holder -p zetty-cli -p zetty-client --target "$t")
  (cd "$SRC" && GHOSTTY_DIR="$ghostty" cargo build -q --release --locked \
    -p zettyd --features tailnet --target "$t")
  DAEMONS+=("$SRC/target/$t/release/zettyd")
  HOLDERS+=("$SRC/target/$t/release/zetty-holder")
  CLIS+=("$SRC/target/$t/release/zetty-rs")
  LIBS+=("$SRC/target/$t/release/libzetty_client.a")
done
lipo -create "${DAEMONS[@]}" -output "$OUT/zettyd"
lipo -create "${HOLDERS[@]}" -output "$OUT/zetty-holder"
lipo -create "${CLIS[@]}" -output "$OUT/zetty-rs"
lipo -create "${LIBS[@]}" -output "$OUT/libzetty_client.a"
for f in zetty-rs zetty-holder libzetty_client.a; do
  if nm -U "$OUT/$f" 2>/dev/null | grep -q '_zt_start'; then
    die "$f carries the server's Tailscale bridge; only zettyd may"
  fi
done
mkdir -p "$OUT/include"
cp "$SRC/crates/zetty-client/include/zetty_client.h" "$OUT/include/"
cat > "$OUT/include/module.modulemap" <<'EOF'
module ZettyClientC {
    header "zetty_client.h"
    link "zetty_client"
    export *
}
EOF
echo "$STAMP_INPUT" > "$OUT/stamp"
echo "server: built for $ARCHS_LIST"
