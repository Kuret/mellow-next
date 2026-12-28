#!/usr/bin/env bash
# The caller owns a fresh temporary directory. Never add this one-run
# root to the host's trust store or mount a CA signing key in a test.
set -euo pipefail
umask 077
cd "${1:?}"
[[ -z $(ls -A) ]]
key=(-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -noenc)
openssl req -x509 "${key[@]}" -subj '/CN=Mellow temporary test root' -days 1 \
    -addext 'basicConstraints=critical,CA:TRUE,pathlen:0' \
    -addext 'keyUsage=critical,keyCertSign,cRLSign' -keyout ca.key -out root.crt
openssl req -new "${key[@]}" -subj '/CN=127.0.0.1' -keyout site.key -out site.csr
printf '%s\n' 'subjectAltName=IP:127.0.0.1' 'basicConstraints=critical,CA:FALSE' \
    'keyUsage=critical,digitalSignature' 'extendedKeyUsage=serverAuth' > ext
openssl x509 -req -in site.csr -extfile ext -days 1 -CA root.crt -CAkey ca.key -out site.crt
# A valid chain for the wrong host, plus a matching name without a
# trusted issuer. Serve all three on different loopback ports.
openssl req -new "${key[@]}" -subj '/CN=other.invalid' -keyout mismatch.key -out mismatch.csr
sed 's/IP:127.0.0.1/DNS:other.invalid/' ext > other.ext
openssl x509 -req -in mismatch.csr -extfile other.ext -days 1 -CA root.crt -CAkey ca.key -out mismatch.crt
rm ca.key
openssl req -new "${key[@]}" -subj '/CN=127.0.0.1' -keyout untrusted.key -out untrusted.csr
openssl x509 -req -in untrusted.csr -extfile ext -days 1 -signkey untrusted.key -out untrusted.crt
openssl verify -verify_ip 127.0.0.1 -CAfile root.crt site.crt
openssl verify -verify_hostname other.invalid -CAfile root.crt mismatch.crt
for cert in mismatch.crt untrusted.crt; do
    if openssl verify -verify_ip 127.0.0.1 -CAfile root.crt "$cert" &>/dev/null; then
        exit 1
    fi
done
