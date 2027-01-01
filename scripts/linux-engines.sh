#!/usr/bin/env bash
# Run a command with disposable, version-pinned x86-64 Linux test helpers.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $(uname -sm) != 'Linux x86_64' ]]; then
    echo 'These helpers require x86-64 Linux.' >&2
    exit 1
fi
umask 077
root="$PWD/target/engines"
cef=$(jq -er .version helpers/cef/sdk.json)
bundle="$root/firefox-162.0.2-cef-${cef%%+*}"
if [[ ! -d $bundle ]]; then
    mkdir -p "$root"
    tmp=$(mktemp -d "$root/.fetch.XXXXXXXX")
    trap 'rm -rf -- "$tmp"' EXIT
    fetch() {
        local file=$1 url=$2 algorithm=$3 digest=$4
        if [[ -n ${MELLOW_DOWNLOAD_CACHE:-} && -f $MELLOW_DOWNLOAD_CACHE/$file ]]; then
            cp -- "$MELLOW_DOWNLOAD_CACHE/$file" "$tmp/$file"
        else
            curl --fail --show-error --location --retry 2 --proto '=https' --proto-redir '=https' \
                --output "$tmp/$file" "$url"
        fi
        printf '%s  %s\n' "$digest" "$tmp/$file" | "$algorithm" --check
    }
    fetch firefox.tar.xz \
        'https://archive.mozilla.org/pub/firefox/releases/162.0.2/linux-x86_64/en-US/firefox-162.0.2.tar.xz' \
        sha512sum 838bb64bf6d99e525fcff914ee0cbfe3a27c2644299eb1af717a50a6653301abf3f92d65c7ec8ef74b9c54c32cb9d01bfdb7eac14c02bc56a6804c6ac79b39aa
    fetch cefclient.tar.bz2 "$(jq -er .linux64.url helpers/cef/sdk.json)" \
        sha256sum "$(jq -er .linux64.sha256 helpers/cef/sdk.json)"
    mkdir -p "$tmp/bin/cef"
    tar -xf "$tmp/firefox.tar.xz" -C "$tmp/bin"
    tar -xf "$tmp/cefclient.tar.bz2" -C "$tmp/bin/cef" --strip-components=1
    mv -T "$tmp/bin" "$bundle"
    rm -rf -- "$tmp"
    trap - EXIT
fi
export MELLOW_FIREFOX="$bundle/firefox/firefox"
export MELLOW_CEF="$bundle/cef/Release/cefsimple"
if [[ $# -eq 0 ]]; then
    set -- cargo run --locked -p mellow-desktop
fi
exec "$@"
