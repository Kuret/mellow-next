#!/usr/bin/env bash
# WebKitGTK requires HTTPS for the __Secure- cookie even on loopback.
# Mount a one-run test CA inside a private network and mount namespace.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
certs=$(mktemp -d)
trap 'rm -rf -- "$certs"' EXIT
scripts/tests/site-certificate.sh "$certs"

trust=()
for path in /etc/ssl/certs/ca-certificates.crt /etc/pki/tls/certs/ca-bundle.crt /etc/ssl/cert.pem; do
    if [[ -f $path ]]; then
        trust+=(--ro-bind "$certs/root.crt" "$(readlink -f "$path")")
        break
    fi
done
for anchors in /etc/ca-certificates/trust-source/anchors /etc/pki/ca-trust/source/anchors; do
    if [[ -d $anchors ]]; then
        anchors=$(readlink -f "$anchors")
        trust+=(--tmpfs "$anchors" --ro-bind "$certs/root.crt" "$anchors/mellow-test.crt")
        break
    fi
done
if [[ ${#trust[@]} == 0 ]]; then
    echo 'Could not find a system trust store for the private WebKit test.' >&2
    exit 1
fi

export MELLOW_BIN=${MELLOW_BIN:-$PWD/target/release}
export MELLOW_CEF_OSR=${MELLOW_CEF_OSR:-$MELLOW_BIN/cef/mellowcef}
export MELLOW_WEBKIT=${MELLOW_WEBKIT:-$MELLOW_BIN/webkit/mellow-webkit}
bwrap --unshare-net --die-with-parent --ro-bind / / "${trust[@]}" \
    --proc /proc --dev /dev --tmpfs /tmp --tmpfs /dev/shm --tmpfs /run \
    --ro-bind "$certs" /tmp/mellow-fixture --setenv MELLOW_FIXTURE_TLS /tmp/mellow-fixture \
    --setenv XDG_RUNTIME_DIR /tmp --setenv TMPDIR /tmp --setenv HOME /tmp \
    --unsetenv WAYLAND_DISPLAY --unsetenv DISPLAY --unsetenv DBUS_SESSION_BUS_ADDRESS \
    -- python3 -B scripts/browser-smoke.py --webkit --device-sites
