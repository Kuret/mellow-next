#!/usr/bin/env bash
# Apply a test link only to loopback in a new, unprivileged Linux network namespace.
set -euo pipefail
profile=loss
if [[ ${1:-} == --shared-10mbit ]]; then
    profile=shared
    shift
fi
if [[ $# -eq 0 ]]; then
    echo "Usage: scripts/with-netem.sh [--shared-10mbit] COMMAND [ARGUMENTS...]" >&2
    exit 2
fi
before=$(readlink /proc/self/ns/net)
# The new shell must expand the namespace ID and positional parameters.
# shellcheck disable=SC2016
exec unshare --user --map-current-user --net --keep-caps bash -euo pipefail -c '
    [[ "$(readlink /proc/self/ns/net)" != "$1" ]]
    [[ "$(ip -o link | wc -l)" == 1 ]]
    profile=$2
    shift 2
    ip link set lo up
    # Limit the total across all clients and the relay in both directions.
    # Run a separate case for loss so a retransmission cannot mask the cost.
    if [[ $profile == shared ]]; then
        tc qdisc add dev lo root netem delay 45ms rate 10mbit
    else
        tc qdisc add dev lo root netem delay 45ms 5ms distribution normal loss random 0.4% seed 20261227
    fi
    trap "tc -s qdisc show dev lo >&2" EXIT
    "$@"
' mellow-netem "$before" "$profile" "$@"
