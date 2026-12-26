#!/usr/bin/env bash
# Apply loss and jitter only to loopback in a new, unprivileged Linux network namespace.
set -euo pipefail
if [[ $# -eq 0 ]]; then
    echo "Usage: scripts/with-netem.sh COMMAND [ARGUMENTS...]" >&2
    exit 2
fi
before=$(readlink /proc/self/ns/net)
# The new shell must expand the namespace ID and positional parameters.
# shellcheck disable=SC2016
exec unshare --user --map-current-user --net --keep-caps bash -euo pipefail -c '
    [[ "$(readlink /proc/self/ns/net)" != "$1" ]]
    [[ "$(ip -o link | wc -l)" == 1 ]]
    shift
    ip link set lo up
    tc qdisc add dev lo root netem delay 45ms 5ms distribution normal loss random 0.4% seed 20261227
    trap "tc -s qdisc show dev lo >&2" EXIT
    "$@"
' mellow-netem "$before" "$@"
