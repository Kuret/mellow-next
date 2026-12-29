#!/usr/bin/env bash
# Entry point of the unpacked offline lab. Use this folder's engines only.
set -euo pipefail
umask 077
ulimit -c 0
folder=$(cd "$(dirname "$0")" && pwd -P)
bin="$folder/runtime"
# shellcheck source=scripts/ladybird-sandbox.sh
source "$folder/scripts/ladybird-sandbox.sh"
sandbox=()
runtime=(--ro-bind "$bin/ladybird" /ladybird)
site_graphics runtime
window_sandbox sandbox "$bin" "$bin/mellow-desktop" /ladybird/bin/mellow-ladybird "$bin/ublock.xpi" "${runtime[@]}"
export MELLOW_SITE_LAUNCHER=Mellow-Ladybird
exec python3 -I "$folder/scripts/ladybird_site.py" "$@" -- "${sandbox[@]}"
