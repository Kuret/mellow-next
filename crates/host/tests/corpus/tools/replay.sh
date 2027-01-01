#!/usr/bin/env bash
# Run a command where every host of the corpus is this machine and nothing else
# exists: namespaces with their own hosts file, certificate store and process
# list. Linux only. Needs no root, but does need certutil from NSS.
#
#   replay.sh cargo test -p mellow-host --test corpus -- --ignored gecko::recorded_pages
set -euo pipefail
tools=$(cd "$(dirname "$0")" && pwd)
if [[ ${1:-} != --inside ]]; then
    work=$(mktemp -d /var/tmp/corpus-replay.XXXXXX)
    inside=
    # The process namespace ends with its first process, and takes every
    # browser along, also when this script is stopped.
    trap '[[ -z $inside ]] || kill "$inside" 2> /dev/null || true; rm -rf "$work"' EXIT
    trap 'exit 143' TERM INT HUP
    mkdir "$work/tls" "$work/nss" "$work/bin"
    "$tools/certificate.sh" "$work/tls"
    { echo '127.0.0.1 localhost'; sed 's/^/127.0.0.1 /' "$work/tls/hosts"; } > "$work/hosts"
    echo 'hosts: files' > "$work/nsswitch.conf"
    # WebKit and Ladybird read the system's store.
    cat /etc/ssl/certs/ca-certificates.crt "$work/tls/root.crt" > "$work/bundle.crt"
    # Chromium and Gecko read a store in their own disposable home or profile.
    certutil -N -d "sql:$work/nss" --empty-password
    certutil -A -d "sql:$work/nss" -t C,, -n corpus -i "$work/tls/root.crt"
    for name in MELLOW_CEF_OSR MELLOW_GECKO; do
        [[ -n ${!name:-} ]] || continue
        if ! helper=$(readlink -e "${!name}"); then
            echo "$name is set to ${!name}, which does not exist." >&2
            exit 1
        fi
        sed "s#@helper#$helper#; s#@nss#$work/nss#" "$tools/trusting-helper.sh" \
            > "$work/bin/$(basename "$helper")"
        chmod +x "$work/bin/$(basename "$helper")"
        export "$name=$work/bin/$(basename "$helper")"
    done
    CORPUS_USER=$(id -u):$(id -g) unshare --user --map-root-user --net --mount --pid --fork \
        --kill-child --mount-proc "$0" --inside "$work" "$@" &
    inside=$!
    wait "$inside"
    exit
fi
work=$2
shift 2
ip link set lo up
echo 0 > /proc/sys/net/ipv4/ip_unprivileged_port_start
mount --bind "$work/hosts" /etc/hosts
mount --bind "$work/nsswitch.conf" /etc/nsswitch.conf
mount --bind "$work/bundle.crt" "$(readlink -f /etc/ssl/certs/ca-certificates.crt)"
# WebKitGTK asks GnuTLS, which reads these anchors where p11-kit has them.
for anchors in /etc/ca-certificates/trust-source/anchors /etc/pki/ca-trust/source/anchors; do
    [[ -d $anchors ]] || continue
    mount -t tmpfs tmpfs "$(readlink -f "$anchors")"
    cp "$work/tls/root.crt" "$anchors/mellow-corpus.crt"
    break
done
# A browser refuses to run as root, so go back to the ordinary user.
export CORPUS_CONTROL=http://127.0.0.1:8199
exec unshare --user --map-user="${CORPUS_USER%:*}" --map-group="${CORPUS_USER#*:}" bash -c '
    set -euo pipefail
    tools=$1 work=$2
    shift 2
    exec 3< <(exec node "$tools/replay-server.mjs" "$work/tls")
    read -r -t 20 _ <&3
    "$@"
' replay "$tools" "$work" "$@"
