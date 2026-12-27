#!/usr/bin/env bash
# Explicit integration test on your own tailnet, with a new relay and
# no real profiles. Run from a Linux host with Serve already available.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
port=${1:-19455}
if [[ -n ${MELLOW_SYNC_LAUNCHER:-} ]]; then
    program=$MELLOW_SYNC_LAUNCHER
else
    cargo build --locked --release -p mellow-relay
    program=scripts/mellow-sync
fi
cargo test --locked --no-run -p mellow-sync --test devices
work=$(mktemp -d)
export MELLOW_RELAY_HOME="$work/relay"
server=
cleanup() {
    trap - EXIT INT TERM HUP
    if [[ -n $server ]]; then
        kill "$server" 2>/dev/null || true
        wait "$server" || true
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP
"$program" init "$port"
start_relay() {
    "$program" serve &
    server=$!
    endpoint=$(<"$MELLOW_RELAY_HOME/endpoint")
    url="https://${endpoint#wss://}"
    for ((i = 0; i < 80; ++i)); do
        kill -0 "$server"
        if [[ $(curl -s -o /dev/null --max-time 2 -w '%{http_code}' "${url%/v1/live}/") == 404 ]]; then
            break
        fi
        sleep 0.25
    done
    (( i < 80 ))
}
unset MELLOW_DRILL_SNAPSHOT
if [[ -n ${MELLOW_DRILL_RESCUE:-} ]]; then
    export MELLOW_DRILL_SNAPSHOT="$work/code.txt"
fi
start_relay
MELLOW_DISPOSABLE_SETUP="$MELLOW_RELAY_HOME/setup-code.txt" \
    cargo test --locked -p mellow-sync --test devices -- personal_https_round_trip --exact --ignored --nocapture
if "$program" reissue >/dev/null 2>&1; then
    echo "The relay reissued a code after first use." >&2
    exit 1
fi
"$program" devices | awk 'NR > 1 { access[$2]++ } END { exit !(access["Active"]==5 && access["Revoked"]==2) }'
"$program" backup "$work/backup.sqlite"
"$program" verify "$work/backup.sqlite"
kill "$server"
wait "$server"
server=

if [[ -n ${MELLOW_DRILL_RESCUE:-} ]]; then
    python3 -B scripts/tests/rescue_prompt.py "$MELLOW_DRILL_RESCUE" "$work/backup.sqlite" \
        "$work/new" "$endpoint" "$MELLOW_DRILL_SNAPSHOT"
    export MELLOW_RELAY_HOME="$work/new/relay"
    "$program" verify "$MELLOW_RELAY_HOME/relay.sqlite"
    start_relay
    MELLOW_DRILL_FRESH="$work/new/recovery-code.txt" \
        cargo test --locked -p mellow-sync --test devices -- drill::join_rebuilt_relay --exact --ignored --nocapture
    "$program" devices | awk 'NR > 1 { access[$2]++ } END { exit !(access["Active"]==2 && !access["Recovery"]) }'
fi
