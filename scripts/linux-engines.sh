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
bundle="$root/firefox-162.0.2-cef-158.0.7-ubo-1.78.2-r2"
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
    fetch cefclient.tar.bz2 \
        'https://cef-builds.spotifycdn.com/cef_binary_158.0.7%2Bg8900448%2Bchromium-158.0.8127.108_linux64_client.tar.bz2' \
        sha256sum 2aa06c0bc9c6c533e48a97e459558095e5e9b4f938fad0ff64a2df95c47b67de
    fetch ublock.xpi \
        'https://addons.mozilla.org/firefox/downloads/file/5456990/ublock_origin-1.78.2.xpi' \
        sha256sum 8e2ab7a53250b3543318fe5bf98c5017333296b5d24d6070add67142818d10fe
    mkdir -p "$tmp/bin/cef"
    tar -xf "$tmp/firefox.tar.xz" -C "$tmp/bin"
    tar -xf "$tmp/cefclient.tar.bz2" -C "$tmp/bin/cef" --strip-components=1
    # The clean and managed copies share read-only program files but have
    # different distribution directories. Never write into a system install.
    cp -al "$tmp/bin/firefox" "$tmp/bin/managed"
    mv "$tmp/ublock.xpi" "$tmp/bin/"
    python3 - "$tmp/bin/managed/distribution/policies.json" "$bundle/ublock.xpi" <<'PY'
import json
from pathlib import Path
import sys

extension = "uBlock0@raymondhill.net"
install = {"installation_mode": "force_installed", "install_url": Path(sys.argv[2]).as_uri()}
options = {"toOverwrite": {
    "filterLists": ["user-filters"],
    "filters": [
        "/ads/*$script,xmlhttprequest,domain=127.0.0.1",
        "127.0.0.1##.ad-banner",
        "127.0.0.1##.mellow-policy-active"
    ]
}}
with open(sys.argv[1], "x") as f:
    json.dump({"policies": {
        "DisableAppUpdate": True,
        "ExtensionSettings": {extension: install},
        "3rdparty": {"Extensions": {extension: options}}
    }}, f)
PY
    mv -T "$tmp/bin" "$bundle"
    rm -rf -- "$tmp"
    trap - EXIT
fi
export MELLOW_FIREFOX="$bundle/firefox/firefox"
export MELLOW_FIREFOX_UBO="$bundle/managed/firefox"
export MELLOW_CEF="$bundle/cef/Release/cefsimple"
if [[ $# -eq 0 ]]; then
    set -- cargo run --locked -p mellow-desktop
fi
exec "$@"
