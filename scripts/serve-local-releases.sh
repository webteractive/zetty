#!/bin/sh
# Shares the local releases (scripts/release.sh --local) on the tailnet only:
# a file server on 127.0.0.1 that `tailscale serve` proxies at
# https://<this Mac's tailnet name>/zetty-releases. Tailscale's macOS app
# cannot serve a folder itself (its sandbox), only proxy to a port.
#
# Usage: scripts/serve-local-releases.sh (start | stop | status)
# The file server lasts until `stop` or a restart of this Mac; `start` again
# brings it back. $ZETTY_LOCAL_RELEASES (default ~/.zetty/local-releases)
# is the folder; $ZETTY_LOCAL_RELEASES_PORT (default 8473) the port. The
# file server's pid and log sit beside it (<folder>.serve/), never in it:
# everything in the folder is in its listing.
set -eu
ROOT=${ZETTY_LOCAL_RELEASES:-$HOME/.zetty/local-releases}
ROOT=${ROOT%/}
PORT=${ZETTY_LOCAL_RELEASES_PORT:-8473}
MOUNT=/zetty-releases
STATE="$ROOT.serve"
PIDFILE="$STATE/pid"
LOG="$STATE/log"

die() { printf '%s\n' "serve-local-releases.sh: $*" >&2; exit 1; }

# The pid in the pidfile is the file server's only while that process is
# still `http.server $PORT`: after a restart it may be anyone's.
running() {
    [ -f "$PIDFILE" ] || return 1
    pid=$(cat "$PIDFILE")
    case "$pid" in ''|*[!0-9]*) return 1 ;; esac
    case "$(ps -p "$pid" -o command= 2>/dev/null)" in
        *http.server\ "$PORT"*) return 0 ;;
        *) return 1 ;;
    esac
}

# Funnel is set per port, so a path added to a funnelled :443 would be on
# the internet, not just the tailnet.
funnelled() {
    tailscale serve status --json 2>/dev/null | /usr/bin/python3 -c '
import json, sys
try:
    funnel = json.load(sys.stdin).get("AllowFunnel") or {}
except ValueError:
    funnel = {}
sys.exit(0 if any(k.endswith(":443") and v for k, v in funnel.items()) else 1)'
}

feed() {
    dns=$(tailscale status --json 2>/dev/null | plutil -extract Self.DNSName raw -o - - 2>/dev/null || true)
    dns=${dns%.}
    [ -n "$dns" ] || die "tailscale has no name for this Mac: is it signed in?"
    echo "https://$dns$MOUNT/release.json"
}

case "${1:-}" in
    start)
        command -v tailscale >/dev/null || die "tailscale (its CLI) is needed"
        [ -d "$ROOT" ] || die "no local releases in $ROOT: cut one with scripts/release.sh --local"
        if funnelled; then
            die "port 443 has Funnel on, so the releases would be public: turn it off (tailscale funnel 443 off) or share them another way"
        fi
        if ! running; then
            rm -f "$PIDFILE"
            mkdir -p "$STATE"
            if lsof -nP -iTCP:"$PORT" -sTCP:LISTEN >/dev/null 2>&1; then
                die "port $PORT is taken: set ZETTY_LOCAL_RELEASES_PORT"
            fi
            nohup /usr/bin/python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$ROOT" \
                >"$LOG" 2>&1 &
            echo $! >"$PIDFILE"
            sleep 1
            running || die "the file server did not start (see $LOG)"
        fi
        tailscale serve --bg --yes --https=443 --set-path "$MOUNT" "http://127.0.0.1:$PORT" >/dev/null \
            || die "tailscale serve could not share it"
        feed
        ;;
    stop)
        tailscale serve --https=443 --set-path "$MOUNT" off >/dev/null 2>&1 || true
        if running; then kill "$(cat "$PIDFILE")"; fi
        rm -f "$PIDFILE"
        echo "stopped sharing $ROOT"
        ;;
    status)
        if running; then echo "sharing $ROOT at $(feed)"; else echo "not sharing"; exit 1; fi
        ;;
    *) die "usage: scripts/serve-local-releases.sh (start | stop | status)" ;;
esac
