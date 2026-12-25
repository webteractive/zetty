#!/usr/bin/env bash
# Runs the remote-machines checklist (.hydra/rules/remote-machines.md →
# Testing) across two Macs with nobody at either one.
#
#   scripts/remote-e2e.sh --peer <user>@<lan-address> [--key <file>]
#                         [--app <zetty.app>] [--no-build] [--keep]
#
# This Mac serves and the peer views. Both run a throwaway copy of the build
# under /tmp/zre (own home, own zmx socket directory), each with its own
# zettyd (a LaunchAgent under a label of the copy's own) that holds its own
# ephemeral Tailscale device, enrolled with a test auth key, so the
# installed apps on both Macs keep their own devices and none of their
# sessions is touched. The peer's installed app is only read, for the
# mixed-version check. Each check prints PASS or FAIL; the exit status is the number of
# failures.
#
# --peer     SSH target for the other Mac (its LAN address). Also read from
#            ZETTY_E2E_PEER.
# --key      SSH key (default ~/.ssh/zetty-e2e when it exists).
# --app      the build to test (default: the Debug product in DerivedData).
# --no-build skip the build (scripts/build.sh).
# --keep     leave both test apps running for a look (tear down by running
#            again, or quit them with their own CLI). The final "this Mac goes"
#            step is skipped, so this Mac's copy stays up too.
#
# Needs: ZETTY_E2E_TAILSCALE_AUTH_KEY in the environment (a reusable,
# ephemeral, pre-approved, untagged auth key: DEVELOPMENT.md), SSH to the
# peer without a password, python3 on the peer, and the peer's own
# Tailscale app running (the non-Zetty refusal check goes through it).
# The peer must be awake and logged in (its screen may be locked); a test
# window opens on each screen.
set -uo pipefail

cd "$(dirname "$0")/.."

PORT=47391
# Today's RemoteProtocol.version, for the stand-in client.
PROTO=$(sed -n 's/.*static let version = \([0-9][0-9]*\).*/\1/p' Sources/ZettyCore/Remote/RemoteWire.swift)
ROOT=/tmp/zre
TEST_APP=$ROOT/zetty.app
TEST_BIN=$TEST_APP/Contents/MacOS/zetty
PEER=${ZETTY_E2E_PEER:-}
KEY=
APP=
BUILD=1
KEEP=0

while [ $# -gt 0 ]; do
    case $1 in
        --peer) PEER=$2; shift 2 ;;
        --key) KEY=$2; shift 2 ;;
        --app) APP=$2; shift 2 ;;
        --no-build) BUILD=0; shift ;;
        --keep) KEEP=1; shift ;;
        -h|--help) sed -n '2,28p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "remote-e2e: unknown argument $1 (see --help)" >&2; exit 64 ;;
    esac
done
[ -n "$PEER" ] || { echo "remote-e2e: name the other Mac with --peer <user>@<lan-address>" >&2; exit 64; }
[ -z "$KEY" ] && [ -f "$HOME/.ssh/zetty-e2e" ] && KEY=$HOME/.ssh/zetty-e2e
[ -n "${ZETTY_E2E_TAILSCALE_AUTH_KEY:-}" ] || {
    echo "remote-e2e: set ZETTY_E2E_TAILSCALE_AUTH_KEY (a reusable, ephemeral, pre-approved auth key; DEVELOPMENT.md)" >&2
    exit 64
}

# MARK: - Helpers

SSH_OPTS=(-o BatchMode=yes -o ConnectTimeout=5 -o ServerAliveInterval=5
          -o ControlMaster=auto -o "ControlPath=/tmp/zre-ssh-%C" -o ControlPersist=120)
[ -n "$KEY" ] && SSH_OPTS+=(-i "$KEY" -o IdentitiesOnly=yes)
peer() { ssh "${SSH_OPTS[@]}" "$PEER" "$@"; }

iz() { CFFIXED_USER_HOME=$ROOT ZMX_DIR=$ROOT/zmx "$TEST_BIN" "$@"; }
peer_iz() { peer "CFFIXED_USER_HOME=$ROOT ZMX_DIR=$ROOT/zmx $TEST_BIN $(printf '%q ' "$@")"; }

now() { perl -MTime::HiRes=time -e 'printf "%.2f\n", time'; }
log() { printf '   %s\n' "$*"; }

FAILS=0
pass() { printf 'PASS  %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*"; FAILS=$((FAILS + 1)); }

# Reads a `zetty remote list --json` report on stdin and answers one question.
#   machine-state <id>          the state that Mac has, or "absent"
#   has-pane <id> <pane>        "yes" when that Mac's workspace has the pane
#   lists <id>                  "yes" when that Mac is listed at all
#   has-project <id> <name>     "yes" when that Mac's workspace has the project
#   shown-panes                 the shown tab's pane ids, space-separated
#   shown-placeholder           what the remote view says instead, if anything
report() {
    python3 -I -c '
import json, sys
try:
    r = json.load(sys.stdin)
except Exception:
    print("unreadable"); sys.exit(0)
q = sys.argv[1:]
ms = {m["id"]: m for m in r.get("machines", [])}
if q[0] == "machine-state":
    print(ms[q[1]]["state"] if q[1] in ms else "absent")
elif q[0] == "lists":
    print("yes" if q[1] in ms else "no")
elif q[0] == "has-pane":
    ws = (ms.get(q[1]) or {}).get("workspace") or {}
    ids = [p["id"] for pr in ws.get("projects", []) for t in pr.get("tabs", []) for p in t.get("panes", [])]
    print("yes" if q[2] in ids else "no")
elif q[0] == "has-project":
    ws = (ms.get(q[1]) or {}).get("workspace") or {}
    print("yes" if any(p.get("name") == q[2] for p in ws.get("projects", [])) else "no")
elif q[0] == "shown-panes":
    print(" ".join((r.get("shown") or {}).get("panes", [])))
elif q[0] == "shown-placeholder":
    print((r.get("shown") or {}).get("placeholder") or "")
' "$@"
}

# wait_for <seconds> <command…>: runs the command every 0.25s until it
# succeeds or the time runs out. Prints the seconds it took.
wait_for() {
    local limit=$1; shift
    local start; start=$(now)
    while :; do
        if "$@" >/dev/null 2>&1; then
            perl -e "printf '%.1f', $(now) - $start"
            return 0
        fi
        if perl -e "exit(($(now) - $start) < $limit ? 1 : 0)"; then
            perl -e "printf '%.1f', $(now) - $start"
            return 1
        fi
        sleep 0.25
    done
}

peer_state_is() { [ "$(peer_iz remote list --json | report machine-state "$1")" = "$2" ]; }
local_state_is() { [ "$(iz remote list --json | report machine-state "$1")" = "$2" ]; }
peer_sees_pane() { [ "$(peer_iz remote list --json | report has-pane "$1" "$2")" = yes ]; }
# Anchored: each pane's relay runs as `-<zetty> attach …` (a login shell's
# exec -l) under a `/usr/bin/login … -c exec -l <zetty> attach …` that
# carries the same words, so a bare `pgrep -f "zetty attach"` counts two.
peer_relays() { peer "pgrep -f '^-?$TEST_BIN attach' | wc -l" | tr -d ' '; }
peer_relays_are() { [ "$(peer_relays)" = "$1" ]; }
peer_relay_pids() { peer "pgrep -f '^-?$TEST_BIN attach' | sort -n | tr '\n' ' '"; }

# MARK: - Teardown

teardown() {
    local status=$?
    trap - EXIT INT TERM
    # The auth key never outlives the run, on either Mac.
    rm -f "$ROOT/.ts-authkey"
    peer "rm -f $ROOT/.ts-authkey" >/dev/null 2>&1
    if [ "$KEEP" = 1 ]; then
        log "--keep: both test apps are still running (iz/peer_iz as in this script)"
    else
        log "tearing down both test apps"
        # Each copy's zettyd (a LaunchAgent under a label of the test copy's
        # own, never the installed app's) goes once nothing wants it.
        local key
        for key in zetty-server zetty-serve zetty-remote-machines; do
            iz config set "$key" false >/dev/null 2>&1
            peer_iz config set "$key" false >/dev/null 2>&1
        done
        sleep 2
        # The apps' unload may not have run, or this copy quit before it
        # (the last section): unload what is left whose plist is under
        # $ROOT, on both Macs (only a test copy's is).
        local unload="for l in \$(launchctl list 2>/dev/null | awk '/co\\.webteractive\\.zetty\\.server\\.home-/{print \$3}'); do
            launchctl print gui/\$(id -u)/\$l 2>/dev/null | grep -q 'path = /private$ROOT/\\|path = $ROOT/' \
                && launchctl bootout gui/\$(id -u)/\$l >/dev/null 2>&1; done"
        sh -c "$unload"
        peer "$unload" >/dev/null 2>&1
        peer_iz quit --kill-sessions --force >/dev/null 2>&1
        iz quit --kill-sessions --force >/dev/null 2>&1
        sleep 2
        peer "pkill -f '^$TEST_BIN' ; rm -rf $ROOT" >/dev/null 2>&1
        pkill -f "^$TEST_BIN" 2>/dev/null
        rm -rf "$ROOT"
        if [ -n "${REAL_SESSIONS:-}" ]; then
            local after; after=$(real_sessions)
            [ "$after" = "$REAL_SESSIONS" ] || echo "WARN  this Mac's real zmx sessions went from $REAL_SESSIONS to $after"
        fi
    fi
    ssh "${SSH_OPTS[@]}" -O exit "$PEER" >/dev/null 2>&1
    exit $status
}

# MARK: - Preflight

echo "== preflight"
peer true || { echo "remote-e2e: can't reach $PEER over SSH without a password" >&2; exit 2; }
[ "$(uname -m)" = "$(peer uname -m)" ] || { echo "remote-e2e: the peer is $(peer uname -m), this Mac $(uname -m)" >&2; exit 2; }
peer 'command -v python3 >/dev/null' || { echo "remote-e2e: the peer has no python3" >&2; exit 2; }

# A test app left by an earlier --keep run goes first.
iz quit --kill-sessions --force >/dev/null 2>&1
peer_iz quit --kill-sessions --force >/dev/null 2>&1
sleep 1

if [ -z "$APP" ]; then
    products=$(xcodebuild -project zetty.xcodeproj -scheme zetty -showBuildSettings 2>/dev/null \
        | awk -F' = ' '/ BUILT_PRODUCTS_DIR/{print $2; exit}')
    APP=$products/zetty.app
fi
if [ "$BUILD" = 1 ]; then
    log "building"
    scripts/build.sh >/tmp/zre-build.log 2>&1 \
        || { echo "remote-e2e: build failed, see /tmp/zre-build.log" >&2; exit 2; }
fi
[ -x "$APP/Contents/MacOS/zetty" ] || { echo "remote-e2e: no app at $APP" >&2; exit 2; }
[ -x "$APP/Contents/Helpers/zmx" ] || { echo "remote-e2e: $APP has no bundled zmx" >&2; exit 2; }
# This Mac's REAL sessions, through the build's own zmx: a Homebrew zmx can't
# see sessions of another zmx version (session-preservation.md).
real_sessions() {
    env -u ZMX_DIR -u CFFIXED_USER_HOME -u ZMX_SESSION "$APP/Contents/MacOS/zetty" zmx list 2>/dev/null \
        | grep -c zetty- || true
}

trap teardown EXIT INT TERM

# MARK: - Launch

echo "== launch"
REAL_SESSIONS=$(real_sessions)
rm -rf "$ROOT"
mkdir -p "$ROOT/.config/zetty" "$ROOT/zmx" "$ROOT/work"
ditto "$APP" "$TEST_APP"
printf 'preserve-sessions = true\nzetty-serve = true\nzetty-remote-machines = true\n' > "$ROOT/.config/zetty/config"
# Each copy enrolls its own ephemeral device with the test auth key, from a
# 0600 file that teardown deletes. In memory only: no Keychain (the peer's is
# locked to SSH) and no file holds the device's state.
(umask 077; printf '%s\n' "$ZETTY_E2E_TAILSCALE_AUTH_KEY" > "$ROOT/.ts-authkey")

# The peer's copy: same bytes, its own home. It serves too, so each side
# also checks that it never lists itself.
peer "pkill -f '^$TEST_BIN' ; rm -rf $ROOT && mkdir -p $ROOT/.config/zetty $ROOT/zmx" >/dev/null 2>&1
copied=0
for attempt in 1 2 3; do   # a relayed link drops the odd large copy
    tar -C "$ROOT" -czf - zetty.app | peer "rm -rf $ROOT/zetty.app && tar -C $ROOT -xzf -" && { copied=1; break; }
    sleep 3
done
[ "$copied" = 1 ] || { fail "copy the build to the peer"; exit 1; }
peer "printf 'zetty-serve = true\nzetty-remote-machines = true\n' > $ROOT/.config/zetty/config"
printf '%s\n' "$ZETTY_E2E_TAILSCALE_AUTH_KEY" | peer "umask 077 && cat > $ROOT/.ts-authkey"

# No TERM or TERM_PROGRAM on either copy, as when the Dock opens Zetty.
env -i HOME="$HOME" USER="$USER" SHELL=/bin/zsh TMPDIR="$TMPDIR" LANG=en_US.UTF-8 \
    PATH="/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin:$HOME/.local/bin" \
    CFFIXED_USER_HOME=$ROOT ZMX_DIR=$ROOT/zmx ZETTY_TAILSCALE_AUTH_KEY_FILE=$ROOT/.ts-authkey \
    "$TEST_BIN" </dev/null >"$ROOT/app.log" 2>&1 &
# The binary directly, as here: `open` can't start a second copy
# (LSMultipleInstancesProhibited) and hands the launch to the installed app.
# Started from SSH it still reaches the peer's window server while that user
# is logged in, and nohup keeps it after the SSH session ends.
peer "cd /tmp && env -u TERM -u TERM_PROGRAM CFFIXED_USER_HOME=$ROOT ZMX_DIR=$ROOT/zmx \
    ZETTY_TAILSCALE_AUTH_KEY_FILE=$ROOT/.ts-authkey \
    nohup $TEST_BIN </dev/null >$ROOT/app.log 2>&1 &"

t=$(wait_for 30 iz status) && pass "test app starts here (${t}s)" || { fail "test app starts here"; exit 1; }
# Its socket under /tmp/zre also proves the environment reached it.
t=$(wait_for 30 peer_iz status) && pass "test app starts on the peer, in its own home (${t}s)" \
    || { fail "test app starts on the peer, in its own home"; exit 1; }
# Each copy's machine ID, made at launch: what the other lists it by.
LOCAL_ID=$(head -n 1 "$ROOT/.zetty/machine-id" 2>/dev/null)
PEER_ID=$(peer "head -n 1 $ROOT/.zetty/machine-id" 2>/dev/null)
log "this copy $LOCAL_ID, the peer's $PEER_ID"

# MARK: - Checks

echo "== serving"
# The node is userspace: neither the test app nor its zettyd binds this
# Mac's own interfaces, Tailscale's or any other.
check_bind() {
    local where=$1 listing=$2
    if [ -z "$listing" ]; then pass "$where listens on none of the Mac's interfaces"
    else fail "$where listens on the Mac's own interfaces: $(printf '%s' "$listing" | tr '\n' ' ')"; fi
}
sleep 3
check_bind "this Mac's test app" "$(lsof -nP -a -p "$(pgrep -f "^$TEST_BIN" | head -1)" -iTCP -sTCP:LISTEN 2>/dev/null | awk 'NR>1{print $9}')"
check_bind "the peer's test app" "$(peer "lsof -nP -a -p \$(pgrep -f '^$TEST_BIN' | head -1) -iTCP -sTCP:LISTEN" 2>/dev/null | awk 'NR>1{print $9}')"
TEST_ZETTYD=$TEST_APP/Contents/Helpers/zettyd
zettyd_up() { pgrep -f "^$TEST_ZETTYD" >/dev/null; }
if t=$(wait_for 30 zettyd_up); then
    pass "this copy's zettyd runs for Other Macs, with zetty-server off (${t}s)"
    check_bind "this Mac's zettyd" "$(lsof -nP -a -p "$(pgrep -f "^$TEST_ZETTYD" | head -1)" -iTCP -sTCP:LISTEN 2>/dev/null | awk 'NR>1{print $9}')"
else
    fail "this copy's zettyd runs for Other Macs, with zetty-server off"
fi

echo "== listing"
t=$(wait_for 60 peer_state_is "$LOCAL_ID" online) && pass "the peer lists this Mac online (${t}s)" \
    || fail "the peer lists this Mac online (still $(peer_iz remote list --json | report machine-state "$LOCAL_ID") after ${t}s)"
# Where the peer reaches this copy: its zettyd's device's tailnet address.
LOCAL_IP=$(peer_iz remote list --json | python3 -I -c 'import json,sys; ms={m["id"]: m for m in json.load(sys.stdin)["machines"]}; print(ms.get(sys.argv[1], {}).get("address") or "")' "$LOCAL_ID")
log "this copy's device is at $LOCAL_IP"
t=$(wait_for 40 local_state_is "$PEER_ID" online) && pass "this Mac lists the peer online (${t}s)" \
    || fail "this Mac lists the peer online (still $(iz remote list --json | report machine-state "$PEER_ID") after ${t}s)"
[ "$(iz remote list --json | report lists "$LOCAL_ID")" = no ] && pass "this Mac doesn't list itself" \
    || fail "this Mac lists itself"
[ "$(peer_iz remote list --json | report lists "$PEER_ID")" = no ] && pass "the peer doesn't list itself" \
    || fail "the peer lists itself"

echo "== mixed versions"
# The peer's INSTALLED app (whatever release it runs, only read here) and
# this copy see each other over Other Macs.
PEER_REAL_ID=$(peer 'head -n 1 ~/.zetty/machine-id' 2>/dev/null)
peer_real_lists_this() {
    [ "$(peer '~/.local/bin/zetty remote list --json' 2>/dev/null | report machine-state "$LOCAL_ID")" = online ]
}
t=$(wait_for 40 peer_real_lists_this) && pass "the peer's installed app ($(peer '~/.local/bin/zetty --version' 2>/dev/null | head -1)) lists this copy online (${t}s)" \
    || fail "the peer's installed app lists this copy online (got $(peer '~/.local/bin/zetty remote list --json' 2>/dev/null | report machine-state "$LOCAL_ID"))"
if [ -n "$PEER_REAL_ID" ]; then
    t=$(wait_for 20 local_state_is "$PEER_REAL_ID" online) && pass "this copy lists the peer's installed app online (${t}s)" \
        || fail "this copy lists the peer's installed app online (still $(iz remote list --json | report machine-state "$PEER_REAL_ID"))"
fi

echo "== snapshots"
P1=$(iz add-project "$ROOT/work" --name e2e-work) || { fail "add a scratch project here"; exit 1; }
log "scratch project e2e-work, pane $P1"
t=$(wait_for 10 peer_sees_pane "$LOCAL_ID" "$P1") && pass "a new project reaches the peer (${t}s)" \
    || fail "a new project reaches the peer (not after ${t}s)"
P2=$(iz new-tab --project e2e-work)
t=$(wait_for 10 peer_sees_pane "$LOCAL_ID" "$P2")
if [ $? = 0 ] && perl -e "exit($t <= 2.5 ? 0 : 1)"; then pass "a new tab reaches the peer within 2.5s (${t}s)"
else fail "a new tab reaches the peer within 2.5s (${t}s)"; fi

echo "== typing through a relay"
# A python pty stands in for a pane: it runs the relay, types a line, and
# prints what came back. The sum proves the shell ran it, not just echoed it.
# peer_relay <home> <mark>: the relay asks the Zetty whose home is <home> to
# dial for it through its zettyd's Tailscale device.
peer_relay() {
    peer "CFFIXED_USER_HOME=$1 python3 -I - $TEST_BIN attach $LOCAL_IP:$P1 'echo \$(($2+1))zre'" <<<"$RELAY_PY"
}
RELAY_PY=$(cat <<'PY'
import fcntl, os, pty, select, signal, struct, sys, termios, time
argv, line = sys.argv[1:-1], sys.argv[-1]
pid, fd = pty.fork()
if pid == 0:
    os.execv(argv[0], argv)
# RELAY_SIZE "rows cols" (24 80); RELAY_HIDE types the hidden marker the
# app types when the pane goes off screen, instead of the line; RELAY_HOLD
# is how long it stays after (4s).
rows, cols = os.environ.get("RELAY_SIZE", "24 80").split()
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", int(rows), int(cols), 0, 0))
out = b""
def pump(seconds):
    global out
    end = time.time() + seconds
    while time.time() < end:
        ready, _, _ = select.select([fd], [], [], 0.1)
        if ready:
            try:
                out += os.read(fd, 65536)
            except OSError:
                return
pump(4)
if os.environ.get("RELAY_HIDE"):
    os.write(fd, b"\x1b_zetty-hidden\x1b\\")
elif line:
    os.write(fd, (line + "\r").encode())
pump(float(os.environ.get("RELAY_HOLD", "4")))
os.kill(pid, signal.SIGTERM)
pump(1)
sys.stdout.write(out.decode("utf-8", "replace"))
PY
)
MARK=$((RANDOM * 7 + 1000))
SUM=$((MARK + 1))
OUT=$(peer_relay "$ROOT" "$MARK")
if printf '%s' "$OUT" | grep -q "${SUM}zre"; then pass "the peer's relay runs a command in this Mac's pane"
else fail "the peer's relay runs a command in this Mac's pane (relay printed: $(printf '%s' "$OUT" | tr -d '\r' | tail -3 | tr '\n' ' '))"; fi
if iz capture --pane "$P1" --lines 40 2>/dev/null | grep -q "^${SUM}zre"; then pass "the command's output is in the pane here"
else fail "the command's output is in the pane here"; fi
t=$(wait_for 5 peer_relays_are 0) && pass "the relay ends with its terminal (${t}s)" || fail "the relay ends with its terminal"

echo "== the viewing screen takes the size"
# zmx gives a session the size of the screen that typed last. Opening a pane
# on the peer takes it without a key typed there (RemoteSizeHandoff): the
# relay's 24x80 reaches the shell, which writes its size on SIGWINCH.
SIZE_FILE=$ROOT/winch-size
iz send --pane "$P1" --enter "trap 'stty size > $SIZE_FILE' WINCH" >/dev/null 2>&1
sleep 1
rm -f "$SIZE_FILE"
size_is() { [ "$(cat "$SIZE_FILE" 2>/dev/null)" = "$1" ]; }
peer "CFFIXED_USER_HOME=$ROOT python3 -I - $TEST_BIN attach $LOCAL_IP:$P1 ''" <<<"$RELAY_PY" >/dev/null &
RELAY_PID=$!
t=$(wait_for 8 size_is "24 80") && pass "opening the pane on the peer gives it the peer's size (${t}s)" \
    || fail "opening the pane on the peer gives it the peer's size (shell saw: $(cat "$SIZE_FILE" 2>/dev/null || echo nothing))"
wait "$RELAY_PID"
wait_for 5 peer_relays_are 0 >/dev/null

echo "== a pane on Zetty's own server"
# A project's new tab starts on this copy's own server (its own folders
# under $ROOT, ServerService.identity); the peer opens it through the
# server's attach, and the session takes the smallest view shown.
SERVER_RS=$TEST_APP/Contents/Helpers/zetty-rs
server_sessions() { ZETTY_SERVER_DIR=$ROOT/zs "$SERVER_RS" session list --json 2>/dev/null; }
mkdir -p "$ROOT/srv"
iz config set zetty-server true >/dev/null 2>&1
server_up() { server_sessions >/dev/null; }
if t=$(wait_for 20 server_up); then
    log "this copy's server answers (${t}s)"
    iz add-project "$ROOT/srv" --name e2e-server >/dev/null
    iz config set --project e2e-server server-panes true >/dev/null 2>&1
    PS=$(iz new-tab --project e2e-server)
    on_server() { server_sessions | grep -q "\"p-$PS"; }
    t=$(wait_for 10 on_server) && pass "a new tab of a server-panes project starts on the server ($PS, ${t}s)" \
        || fail "a new tab of a server-panes project starts on the server ($PS: $(server_sessions | head -c 200))"
    wait_for 10 peer_sees_pane "$LOCAL_ID" "$PS" >/dev/null
    MARK=$((RANDOM * 7 + 1000))
    OUT=$(peer "CFFIXED_USER_HOME=$ROOT python3 -I - $TEST_BIN attach $LOCAL_IP:$PS 'echo \$(($MARK+1))zre'" <<<"$RELAY_PY")
    if printf '%s' "$OUT" | grep -q "$((MARK + 1))zre"; then pass "the peer's relay runs a command in this Mac's server pane"
    else fail "the peer's relay runs a command in this Mac's server pane (relay printed: $(printf '%s' "$OUT" | tr -d '\r' | tail -3 | tr '\n' ' '))"; fi
    wait_for 5 peer_relays_are 0 >/dev/null
    SIZE_FILE=$ROOT/winch-size-server
    iz send --pane "$PS" --enter "trap 'stty size > $SIZE_FILE' WINCH" >/dev/null 2>&1
    sleep 1
    rm -f "$SIZE_FILE"
    # Only the peer's views are certain to count: this copy's pane is in a
    # project its window may not show, or the window may be covered, and a
    # view off screen never sizes the session. Each size below is smaller
    # than any this Mac's window would give.
    peer "RELAY_SIZE='22 70' CFFIXED_USER_HOME=$ROOT python3 -I - $TEST_BIN attach $LOCAL_IP:$PS ''" <<<"$RELAY_PY" >/dev/null &
    RELAY_PID=$!
    t=$(wait_for 8 size_is "22 70") && pass "opening the server pane on the peer gives it the peer's size (${t}s)" \
        || fail "opening the server pane on the peer gives it the peer's size (shell saw: $(cat "$SIZE_FILE" 2>/dev/null || echo nothing))"
    wait "$RELAY_PID"
    wait_for 5 peer_relays_are 0 >/dev/null
    # Two views on the peer: 24x80, then 20x60, which goes off screen, then
    # another 20x60 that leaves. Last attach wins would keep 20x60; the
    # smallest view shown gives 24x80 back each time.
    peer "RELAY_HOLD=24 CFFIXED_USER_HOME=$ROOT python3 -I - $TEST_BIN attach $LOCAL_IP:$PS ''" <<<"$RELAY_PY" >/dev/null &
    BIG_PID=$!
    wait_for 8 size_is "24 80" >/dev/null
    peer "RELAY_SIZE='20 60' RELAY_HIDE=1 CFFIXED_USER_HOME=$ROOT python3 -I - $TEST_BIN attach $LOCAL_IP:$PS ''" <<<"$RELAY_PY" >/dev/null &
    SMALL_PID=$!
    t=$(wait_for 8 size_is "20 60") && pass "a smaller view on the peer sizes the server pane (${t}s)" \
        || fail "a smaller view on the peer sizes the server pane (shell saw: $(cat "$SIZE_FILE" 2>/dev/null || echo nothing))"
    t=$(wait_for 8 size_is "24 80") && pass "that view going off screen gives the size to the views still shown (${t}s)" \
        || fail "that view going off screen gives the size to the views still shown (shell saw: $(cat "$SIZE_FILE" 2>/dev/null || echo nothing))"
    peer "RELAY_SIZE='20 60' RELAY_HOLD=1 CFFIXED_USER_HOME=$ROOT python3 -I - $TEST_BIN attach $LOCAL_IP:$PS ''" <<<"$RELAY_PY" >/dev/null &
    LEAVING_PID=$!
    wait_for 8 size_is "20 60" >/dev/null
    t=$(wait_for 12 size_is "24 80") && pass "a view that leaves gives its size back (${t}s)" \
        || fail "a view that leaves gives its size back (shell saw: $(cat "$SIZE_FILE" 2>/dev/null || echo nothing))"
    wait "$SMALL_PID" "$LEAVING_PID" "$BIG_PID"
    wait_for 5 peer_relays_are 0 >/dev/null
else
    fail "this copy's server starts (zetty-server)"
fi

echo "== who may connect"
# relay_refused <name> <home> <expected words>: the relay is turned away
# with those words, and nothing it typed ran here.
relay_refused() {
    local mark=$((RANDOM * 7 + 1000))
    local out; out=$(peer_relay "$2" "$mark")
    if printf '%s' "$out" | grep -q "$3" && ! printf '%s' "$out" | grep -q "$((mark + 1))zre" \
        && ! iz capture --pane "$P1" --lines 40 2>/dev/null | grep -q "^$((mark + 1))zre"; then
        pass "$1"
    else
        fail "$1 (relay printed: $(printf '%s' "$out" | tr -d '\r' | tail -2 | tr '\n' ' '))"
    fi
}
peer "rm -rf $ROOT-nozetty && mkdir -p $ROOT-nozetty"
relay_refused "a relay with no Zetty to dial for it says so" "$ROOT-nozetty" "isn't running on this Mac"
peer "rm -rf $ROOT-nozetty"
# A client through the peer Mac's own Tailscale device, as a container, a VM
# or a second macOS user there would connect: Glen's machine, not a Zetty.
# This copy's zettyd turns it away before the app hears of it.
peer_client() {
    peer "ZRE_PROTO=$PROTO python3 -I - $LOCAL_IP $PORT" <<'PY'
import json, os, socket, struct, sys
host, port = sys.argv[1], int(sys.argv[2])
def read(conn):
    head = conn.recv(4, socket.MSG_WAITALL)
    if len(head) < 4: return None
    return json.loads(conn.recv(struct.unpack(">I", head)[0], socket.MSG_WAITALL))
try:
    conn = socket.create_connection((host, port), timeout=10)
    answer = read(conn)
    print(answer.get("type") if answer else "closed", (answer or {}).get("reason", ""))
except Exception as error:
    print("unreachable", error)
PY
}
answer=$(peer_client)
case $answer in
    "refused "*"isn't a Zetty"*) pass "a client through the peer Mac's own Tailscale device is refused: ${answer#refused }" ;;
    *) fail "a client through the peer Mac's own Tailscale device is refused (got: $answer)" ;;
esac

echo "== the remote view"
P3=$(iz split --pane "$P1")
log "split pane $P3"
wait_for 10 peer_sees_pane "$LOCAL_ID" "$P3" >/dev/null
if peer_iz remote open "$LOCAL_ID" e2e-work >/dev/null; then
    shown=$(peer_iz remote list --json | report shown-panes)
    count=$(printf '%s' "$shown" | wc -w | tr -d ' ')
    log "the peer shows: $shown"
    t=$(wait_for 10 peer_relays_are "$count") && pass "one relay per shown pane ($count, ${t}s)" \
        || fail "one relay per shown pane (want $count, have $(peer_relays))"
    iz close --pane "$P3" --force >/dev/null
    t=$(wait_for 5 peer_relays_are $((count - 1))) && pass "closing a pane here ends its relay there (${t}s)" \
        || fail "closing a pane here ends its relay there (have $(peer_relays))"

    echo "== leaving and coming back"
    before=$(peer_relay_pids)
    peer_iz remote close >/dev/null
    sleep 2
    after=$(peer_relay_pids)
    [ -n "$before" ] && [ "$after" = "$before" ] && pass "leaving the view keeps its panes connected" \
        || fail "leaving the view keeps its panes connected (relays $before -> $after)"
    peer_iz remote open "$LOCAL_ID" e2e-work >/dev/null
    sleep 2
    again=$(peer_relay_pids)
    [ "$again" = "$before" ] && pass "coming back shows them without reconnecting" \
        || fail "coming back shows them without reconnecting (relays $before -> $again)"
    peer_iz remote close >/dev/null
else
    fail "the peer opens this Mac's project: $(peer_iz remote open "$LOCAL_ID" e2e-work 2>&1)"
fi

echo "== commands from the peer"
# zetty remote run: the peer's CLI runs verbs on this Mac's copy, through
# the peer's app and its node. Paths are this Mac's; panes are named in full.
rr() { peer_iz remote run "$LOCAL_ID" "$@"; }
P4=$(rr new-tab --project e2e-work 2>/dev/null)
if [[ "$P4" =~ ^[0-9a-f]{8}$ ]] && iz status --json | grep -q "$P4"; then
    pass "a tab opened from the peer is here ($P4)"
else
    fail "a tab opened from the peer is here (got: $P4 $(rr new-tab --project e2e-work 2>&1))"
fi
rr send --pane "$P4" --enter 'echo remote-run-$((6 * 7))' >/dev/null 2>&1
captured() { rr capture --pane "$P4" 2>/dev/null | grep -q remote-run-42; }
t=$(wait_for 10 captured) && pass "send and capture from the peer (${t}s)" \
    || fail "send and capture from the peer ($(rr capture --pane "$P4" 2>&1 | tail -2))"
rr send --pane "$P4" --enter 'sleep 900' >/dev/null 2>&1
sleep 1.5
if rr close --pane "$P4" >/dev/null 2>&1; then
    fail "a busy pane is refused without --force"
else
    pass "a busy pane is refused without --force"
fi
pane_gone() { ! iz status --json | grep -q "$P4"; }
rr close --pane "$P4" --force >/dev/null 2>&1
t=$(wait_for 5 pane_gone) && pass "--force closes it (${t}s)" || fail "--force closes it"
# A close from elsewhere must not move this Mac's window (phase 4). Tabs A,
# B (split in two) and C; with C selected, closing one of B's panes, then
# all of tab A before it, leaves C selected.
PA=$(rr new-tab --project e2e-work 2>/dev/null)
PB=$(rr new-tab --project e2e-work 2>/dev/null)
PB2=$(rr split --pane "$PB" 2>/dev/null)
PC=$(rr new-tab --project e2e-work 2>/dev/null)
rr focus --pane "$PC" >/dev/null 2>&1
selected_tab_has() {
    iz status --json | python3 -c '
import json, sys
pane = sys.argv[1]
for project in json.load(sys.stdin).get("projects", []):
    for tab in project.get("tabs", []):
        if any(p.get("id") == pane for p in tab.get("panes", [])):
            sys.exit(0 if tab.get("isActive") and project.get("isActive") else 1)
sys.exit(1)' "$1"
}
# --force: a pane this new may still be starting its shell, which reads as
# busy; what's checked here is the selection, not the busy gate.
rr close --pane "$PB" --force >/dev/null 2>&1
rr close --pane "$PA" --tab --force >/dev/null 2>&1
sleep 0.5
if [[ "$PA$PB$PB2$PC" =~ ^[0-9a-f]{32}$ ]] && ! iz status --json | grep -q "$PB" \
   && ! iz status --json | grep -q "$PA" && selected_tab_has "$PC"; then
    pass "close elsewhere leaves the selected tab"
else
    fail "close elsewhere leaves the selected tab ($PA $PB $PB2 $PC: $(iz status | head -14 | tr '\n' ' '))"
fi
rr close --pane "$PB2" --tab >/dev/null 2>&1
rr close --pane "$PC" >/dev/null 2>&1
mkdir -p "$ROOT/zre-rr"
# Quoted by hand: bash 3.2's printf %q (peer_iz) leaves a leading ~ bare, and
# the peer's shell would expand it to the peer's home before Zetty saw it.
rr_tilde() { peer "CFFIXED_USER_HOME=$ROOT ZMX_DIR=$ROOT/zmx $TEST_BIN remote run $LOCAL_ID add-project '~/zre-rr' --name rr"; }
rr_tilde >/dev/null 2>&1
iz status | grep -q "$ROOT/zre-rr" && pass "a ~ path lands under this Mac's home" \
    || fail "a ~ path lands under this Mac's home ($(rr_tilde 2>&1))"
# The workspace's shape, not every byte: a pane that just started (the rr
# project above) is still changing its title and directory.
shape() {
    iz status --json | python3 -c '
import json, sys
for project in json.load(sys.stdin).get("projects", []):
    print(project.get("name"), [[p.get("id") for p in tab.get("panes", [])] for tab in project.get("tabs", [])])'
}
before=$(shape)
if ! rr close >/dev/null 2>&1 && ! rr add-project ./x >/dev/null 2>&1 \
   && [ "$(shape)" = "$before" ]; then
    pass "a command with no pane or a relative path is refused and changes nothing"
else
    fail "a command with no pane or a relative path is refused and changes nothing"
fi

echo "== this Mac's zettyd restarts"
# An update, a sign-in move or a crash restarts zettyd, which ends every
# Other Macs connection without a word to the peer (its netstack dies).
# A shown pane's relay must let go of that dead link by itself (the pane
# heartbeat) rather than wait for a keystroke; it then dials again, which
# reaches a real Mac's device at its same address. This copy's device
# lives in memory (an auth key), so it comes back at a new one: what is
# checked here is the letting go. (Panes kept out of view end with any
# outage, as when this Mac goes; reopening reconnects.)
test_label() {
    launchctl list 2>/dev/null | awk '/co\.webteractive\.zetty\.server\.home-/{print $3}' | while read -r l; do
        launchctl print "gui/$(id -u)/$l" 2>/dev/null | grep -q "path = /private$ROOT/\|path = $ROOT/" && echo "$l"
    done | head -1
}
# A relay's link: the unix sockets it holds (from the peer's zettyd).
relay_links() {
    [ -n "$1" ] || return 0
    peer "lsof -a -p $(printf '%s' "$1" | tr -s ' ' ',' | sed 's/,$//') -U -F d 2>/dev/null | grep '^d' | sort -u | tr '\n' ' '"
}
peer_iz remote open "$LOCAL_ID" e2e-work >/dev/null 2>&1
sleep 2
shown_relays=$(peer_relay_pids)
links=$(relay_links "$shown_relays")
label=$(test_label)
if [ -n "$links" ] && [ -n "$label" ]; then
    launchctl kickstart -k "gui/$(id -u)/$label"
    let_go() {
        local now l; now=" $(relay_links "$shown_relays") "
        for l in $links; do case "$now" in *" $l "*) return 1 ;; esac; done
    }
    t=$(wait_for 75 let_go) && pass "a shown pane lets go of its dead link after this Mac's zettyd restarts (${t}s)" \
        || fail "a shown pane lets go of its dead link after this Mac's zettyd restarts (links $links -> $(relay_links "$shown_relays"))"
    peer_iz remote close >/dev/null 2>&1
else
    fail "a shown pane lets go of its dead link after this Mac's zettyd restarts (links: ${links:-none}, label: ${label:-none})"
fi

if [ "$KEEP" = 1 ]; then
    # --keep leaves both copies up, so the last section (which quits this
    # one) is skipped.
    echo "== this Mac goes: skipped (--keep)"
else
    echo "== this Mac goes"
    # Quit from the peer. This Mac answers before it goes (the answer is
    # queued before it stops serving), so the peer is told it worked; a
    # quit that didn't reach it falls back to this Mac's own CLI.
    if out=$(rr quit --kill-sessions --force 2>&1); then
        pass "the peer is told its quit worked"
    else
        fail "the peer is told its quit worked (got: $out)"
    fi
    app_gone() { ! pgrep -f "^$TEST_BIN\$" >/dev/null; }
    t=$(wait_for 10 app_gone) && pass "the peer quits this Mac's copy (${t}s)" \
        || { fail "the peer quits this Mac's copy"; iz quit --kill-sessions --force >/dev/null 2>&1; }
    t=$(wait_for 5 peer_relays_are 0) && pass "panes kept out of view end once this Mac goes (${t}s)" \
        || fail "panes kept out of view end once this Mac goes (have $(peer_relays))"
    # Its zettyd keeps the Mac's device on the tailnet with the app closed,
    # and tells callers so.
    zettyd_up && pass "this copy's zettyd keeps running after the app quit" \
        || fail "this copy's zettyd keeps running after the app quit"
    peer_told_closed() { peer_iz remote list --json | grep -q "Zetty isn't open on"; }
    t=$(wait_for 40 peer_told_closed) && pass "the peer is told Zetty isn't open on this Mac (${t}s)" \
        || fail "the peer is told Zetty isn't open on this Mac (has $(peer_iz remote list --json | report machine-state "$LOCAL_ID"))"

fi

echo "== $FAILS failed"
echo "Not covered here: the sidebar's look."
exit "$FAILS"
