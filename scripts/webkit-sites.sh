#!/usr/bin/env bash
# WebKitGTK requires HTTPS for the __Secure- cookie even on loopback.
# Mount a one-run test CA inside a private network and mount namespace.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
certs=$(mktemp -d)
trap 'rm -rf -- "$certs"' EXIT
(
    cd "$certs"
    key=(-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -noenc)
    openssl req -x509 "${key[@]}" -subj '/CN=Mellow temporary test root' -days 1 \
        -addext 'basicConstraints=critical,CA:TRUE,pathlen:0' \
        -addext 'keyUsage=critical,keyCertSign,cRLSign' -keyout ca.key -out root.crt
    openssl req -new "${key[@]}" -subj '/CN=127.0.0.1' -keyout site.key -out site.csr
    printf '%s\n' 'subjectAltName=IP:127.0.0.1' 'basicConstraints=critical,CA:FALSE' \
        'keyUsage=critical,digitalSignature' 'extendedKeyUsage=serverAuth' > ext
    openssl x509 -req -in site.csr -extfile ext -days 1 -CA root.crt -CAkey ca.key -out site.crt
    rm ca.key
    openssl verify -verify_ip 127.0.0.1 -CAfile root.crt site.crt
)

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
