#!/usr/bin/env bash
# Run a command where every host of the corpus is this machine and nothing else
# exists: a network namespace with its own hosts file and certificate store.
# Linux only. Needs no root.
#
#   replay.sh cargo test -p mellow-host --test corpus -- --ignored gecko::recorded_pages
set -euo pipefail
tools=$(cd "$(dirname "$0")" && pwd)
if [[ ${1:-} != --inside ]]; then
    work=$(mktemp -d /var/tmp/corpus-replay.XXXXXX)
    trap 'rm -rf "$work"' EXIT
    mkdir "$work/tls"
    "$tools/certificate.sh" "$work/tls"
    { echo '127.0.0.1 localhost'; sed 's/^/127.0.0.1 /' "$work/tls/hosts"; } > "$work/hosts"
    echo 'hosts: files' > "$work/nsswitch.conf"
    # WebKit and Ladybird read the system's store. An adapter with a store of
    # its own finds the root in CORPUS_ROOT_CERTIFICATE.
    cat /etc/ssl/certs/ca-certificates.crt "$work/tls/root.crt" > "$work/bundle.crt"
    CORPUS_USER=$(id -u):$(id -g) unshare --user --map-root-user --net --mount \
        "$0" --inside "$work" "$@"
    exit
fi
work=$2
shift 2
ip link set lo up
echo 0 > /proc/sys/net/ipv4/ip_unprivileged_port_start
mount --bind "$work/hosts" /etc/hosts
mount --bind "$work/nsswitch.conf" /etc/nsswitch.conf
mount --bind "$work/bundle.crt" "$(readlink -f /etc/ssl/certs/ca-certificates.crt)"
# A browser refuses to run as root, so go back to the ordinary user.
export CORPUS_ROOT_CERTIFICATE=$work/tls/root.crt CORPUS_CONTROL=http://127.0.0.1:8199
exec unshare --user --map-user="${CORPUS_USER%:*}" --map-group="${CORPUS_USER#*:}" bash -c '
    set -euo pipefail
    tools=$1 work=$2
    shift 2
    exec 3< <(exec node "$tools/replay-server.mjs" "$work/tls")
    server=$!
    trap "kill $server 2> /dev/null || true" EXIT
    read -r -t 20 _ <&3
    "$@"
' replay "$tools" "$work" "$@"
