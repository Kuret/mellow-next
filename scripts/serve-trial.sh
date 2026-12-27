#!/usr/bin/env bash
# Keep the HTTPS mapping in the same foreground process group as its private
# backend. No permanent Serve setting, system service or public listener.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
root=$(realpath -e "${1:?Pass the private trial directory.}")
port=${2:-9443}
[[ $port =~ ^[0-9]{1,5}$ && $port -gt 0 && $port -le 65535 ]]
[[ -x $root/mellow-lab && -f $root/peers/peer-1.mellow.json ]]
exec 9>"$root/lock"
flock -n 9
[[ ! -e $root/relay.sock ]]
dns=$(tailscale status --json | jq -er '.Self.DNSName | rtrimstr(".") | select(length > 0)')
endpoint=$(jq -er '.endpoint' "$root/peers/peer-1.mellow.json")
[[ $endpoint == "wss://$dns:$port/v1/live" ]]
tailscale serve status --json | jq -e --arg p "$port" '[.. | objects | .TCP? // empty | has($p)] | any | not' >/dev/null
relay=
proxy=
cleanup() {
    trap - INT TERM
    if [[ -n $proxy ]]; then
        kill "$proxy" 2>/dev/null || true
        wait "$proxy" || true
    fi
    if [[ -n $relay ]]; then
        kill "$relay" 2>/dev/null || true
        wait "$relay" || true
    fi
    rm -f -- "$root/relay.sock" "$root/server.pid"
}
trap cleanup EXIT
trap 'exit 0' TERM INT
echo "$$" > "$root/server.pid"
"$root/mellow-lab" trial "$root" &
relay=$!
for ((i = 0; i < 100; ++i)); do
    [[ -S $root/relay.sock ]] && break
    kill -0 "$relay"
    sleep 0.1
done
[[ -S $root/relay.sock ]]
tailscale serve --https="$port" "unix:$root/relay.sock" &
proxy=$!
wait -n "$relay" "$proxy"
