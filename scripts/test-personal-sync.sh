#!/usr/bin/env bash
# Fresh accounts only. --direct uses a dedicated loopback listener without
# Tailscale. The default runs on your tailnet with Serve already available.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
direct=false
if [[ ${1:-} == --direct ]]; then direct=true; shift; fi
port=${1:-19455}
[[ $port =~ ^[0-9]{4,5}$ && $port -ge 1024 && $port -le 65535 ]]
if [[ -n ${MELLOW_SYNC_LAUNCHER:-} ]]; then
    program=$MELLOW_SYNC_LAUNCHER
else
    cargo build --locked --release -p mellow-relay
    program=scripts/mellow-sync
fi
current_program=$program
if [[ -n ${MELLOW_DRILL_PREVIOUS:-} ]]; then
    program=$MELLOW_DRILL_PREVIOUS
    [[ -x $program && ! $program -ef $current_program ]]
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
if $direct; then
    export MELLOW_LISTEN="127.0.0.1:$port"
    "$program" init-direct "$MELLOW_LISTEN"
    cp "$MELLOW_RELAY_HOME/setup-code.txt" "$work/old"
    "$program" reissue
    if cmp -s "$work/old" "$MELLOW_RELAY_HOME/setup-code.txt"; then
        echo "Reissuing the test code left the original code in place." >&2
        exit 1
    fi
else
    "$program" init "$port"
fi
stop_relay() {
    kill "$server"
    wait "$server" || [[ $? == 143 ]]
    server=
}
start_relay() {
    "$program" serve "$@" &
    server=$!
    endpoint=$(<"$MELLOW_RELAY_HOME/endpoint")
    url="https://${endpoint#wss://}"
    for ((i = 0; i < 80; ++i)); do
        kill -0 "$server"
        if $direct; then
            if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then break; fi
        elif [[ $(curl -s -o /dev/null --max-time 2 -w '%{http_code}' "${url%/v1/live}/") == 404 ]]; then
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
if [[ -n ${MELLOW_DRILL_PREVIOUS:-} ]]; then
    "$program" backup "$work/previous.sqlite"
    "$program" devices >"$work/devices"
    stop_relay
    program=$current_program
    "$program" verify "$work/previous.sqlite"
    start_relay
    "$program" devices >"$work/after"
    cmp "$work/devices" "$work/after"
fi
if $direct; then
    # Keep the original one-time code for the restore. A move changes
    # the network key without invalidating the saved recovery envelope.
    "$program" renew-direct
    "$program" server-code >"$work/current"
    grep -q '^mellow-server-v1:' "$work/current"
    kill -0 "$server"
fi
"$program" backup "$work/backup.sqlite"
"$program" verify "$work/backup.sqlite"
stop_relay

if [[ -n ${MELLOW_DRILL_RESCUE:-} ]]; then
    # Restore the unattended copy from a live relay with a recovery slot.
    mkdir -m 700 "$work/daily"
    start_relay --daily-backups "$work/daily"
    for ((i=0; i<100; ++i)); do
        kill -0 "$server"
        if copy=$("$program" list-backups "$work/daily" 2>/dev/null) && [[ -f $copy ]]; then
            break
        fi
        sleep 0.1
    done
    ((i < 100))
    "$program" verify "$copy"
    stop_relay
    mode=()
    if $direct; then
        endpoint="$MELLOW_LISTEN"
        mode=(--direct)
    fi
    python3 -B scripts/tests/rescue_prompt.py "$MELLOW_DRILL_RESCUE" "$copy" \
        "$work/new" "$endpoint" "$MELLOW_DRILL_SNAPSHOT" "${mode[@]}"
    if $direct; then
        if cmp -s "$work/new/relay/relay.key" "$MELLOW_RELAY_HOME/relay.key"; then
            echo "The restored relay reused its old identity." >&2
            exit 1
        fi
    fi
    export MELLOW_RELAY_HOME="$work/new/relay"
    "$program" verify "$MELLOW_RELAY_HOME/relay.sqlite"
    start_relay
    MELLOW_DRILL_FRESH="$work/new/recovery-code.txt" \
        cargo test --locked -p mellow-sync --test devices -- drill::join_rebuilt_relay --exact --ignored --nocapture
    "$program" devices | awk 'NR > 1 { access[$2]++ } END { exit !(access["Active"]==2 && !access["Recovery"]) }'
fi
