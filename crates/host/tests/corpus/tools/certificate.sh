#!/usr/bin/env bash
# One certificate for every host in the corpus, from a root that exists for a
# day in this folder only. Never add it to the trust store of a machine.
set -euo pipefail
umask 077
pages=$(cd "$(dirname "$0")/../pages" && pwd)
cd "${1:?an empty folder}"
[[ -z $(ls -A) ]]
# The pages report to corpus.test, which no list names.
{
    echo corpus.test
    grep -ohE '"(url|top)": ?"[a-z]+://[^/":]+' "$pages"/*/requests.json | sed 's#.*://##'
} | sort -u > hosts
key=(-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -noenc)
openssl req -x509 "${key[@]}" -subj '/CN=Mellow corpus root' -days 1 \
    -addext 'basicConstraints=critical,CA:TRUE,pathlen:0' \
    -addext 'keyUsage=critical,keyCertSign,cRLSign' -keyout ca.key -out root.crt 2> /dev/null
openssl req -new "${key[@]}" -subj '/CN=corpus' -keyout site.key -out site.csr 2> /dev/null
{
    printf 'basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n'
    printf 'subjectAltName=%s\n' "$(sed 's/^/DNS:/' hosts | paste -sd,)"
} > ext
openssl x509 -req -in site.csr -extfile ext -days 1 -CA root.crt -CAkey ca.key -out site.crt 2> /dev/null
rm ca.key site.csr ext
