#!/usr/bin/env bash
# Launcher for the extracted private Linux test build.
set -euo pipefail
umask 077
root=$(cd -P "$(dirname "$0")" && pwd)
export MELLOW_FIREFOX="$root/firefox/firefox"
export MELLOW_CEF="$root/cef/cefsimple"
export MELLOW_CEF_OSR="$root/cef/mellowcef"
if [[ ${1:-} == --chromium-ubo ]]; then
    shift
    export MELLOW_CEF_UBO="$root/cef-ubo/mellowcef"
    if [[ ! -x $MELLOW_CEF_UBO || ! -f $root/cef-ubo/mellow-ublock/manifest.json ]]; then
        echo 'This build is missing the experimental Chromium helper for uBlock Origin.' >&2
        exit 1
    fi
fi
# The managed kiosk is used only by the synthetic lab. A normal browser
# launch, including a URL handed to an existing window, needs no writes here.
lab=0
for arg in "$@"; do
    case "$arg" in
        --lab|--trace) lab=1 ;;
    esac
done
if [[ $lab == 0 && ${1:-} != demo ]]; then
    exec "$root/mellow-desktop" "$@"
fi
# Use a private policy directory per launch. The package can move without
# leaving an absolute path to the extension on the machine that built it.
run=$(mktemp -d "$root/.run.XXXXXXXX")
trap 'rm -rf -- "$run"' EXIT
cp -al "$root/firefox" "$run/managed"
python3 "$root/firefox-policy.py" "$run/managed/distribution/policies.json" "$root/ublock.xpi"
export MELLOW_FIREFOX_UBO="$run/managed/firefox"

if [[ ${1:-} == demo ]]; then
    "$root/mellow-lab" "$@"
else
    "$root/mellow-desktop" "$@"
fi
