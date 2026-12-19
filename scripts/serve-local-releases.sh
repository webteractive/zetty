#!/bin/sh
# Shares the local releases (scripts/release.sh --local) on the tailnet only:
# a file server on 127.0.0.1 that `tailscale serve` proxies at
# https://<this Mac's tailnet name>/zetty-releases. Tailscale's macOS app
# cannot serve a folder itself (its sandbox), only proxy to a port.
#
# Usage: scripts/serve-local-releases.sh (start | stop | status)
# The file server lasts until `stop` or a restart of this Mac; `start` again
# brings it back. $ZETTY_LOCAL_RELEASES (default ~/.zetty/local-releases)
# is the folder; $ZETTY_LOCAL_RELEASES_PORT (default 8473) the port.
set -eu
ROOT=${ZETTY_LOCAL_RELEASES:-$HOME/.zetty/local-releases}
PORT=${ZETTY_LOCAL_RELEASES_PORT:-8473}
MOUNT=/zetty-releases
PIDFILE="$ROOT/.server.pid"

die() { printf '%s\n' "serve-local-releases.sh: $*" >&2; exit 1; }

running() {
    [ -f "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null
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
        if ! running; then
            if lsof -nP -iTCP:"$PORT" -sTCP:LISTEN >/dev/null 2>&1; then
                die "port $PORT is taken: set ZETTY_LOCAL_RELEASES_PORT"
            fi
            nohup /usr/bin/python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$ROOT" \
                >"$ROOT/.server.log" 2>&1 &
            echo $! >"$PIDFILE"
            sleep 1
            running || die "the file server did not start (see $ROOT/.server.log)"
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
