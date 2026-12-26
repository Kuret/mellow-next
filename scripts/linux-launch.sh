#!/usr/bin/env bash
# Launcher for the extracted private Linux test build.
set -euo pipefail
umask 077
root=$(cd -P "$(dirname "$0")" && pwd)
export MELLOW_FIREFOX="$root/firefox/firefox"
export MELLOW_CEF="$root/cef/cefsimple"
export MELLOW_CEF_OSR="$root/cef/mellowcef"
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
