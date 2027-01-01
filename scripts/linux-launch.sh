#!/usr/bin/env bash
# Launcher for the extracted private Linux test build.
set -euo pipefail
umask 077
root=$(cd -P "$(dirname "$0")" && pwd)
export MELLOW_FIREFOX="$root/firefox/firefox"
# Earlier versions passed their own Chromium on to every program they started,
# such as a file manager that now opens this one.
unset MELLOW_CEF MELLOW_CEF_OSR MELLOW_CEF_UBO
while [[ $# -gt 0 ]]; do
    case "$1" in
        # Chromium always runs uBlock Origin. Shortcuts from earlier builds
        # can still pass the option that used to turn it on.
        --chromium-ubo) ;;
        --webkit)
            export MELLOW_WEBKIT="$root/webkit/mellow-webkit"
            if [[ ! -x $MELLOW_WEBKIT ]]; then
                echo 'This build does not include the WebKit helper.' >&2
                exit 1
            fi
            if ! timeout -k 1s 3s env -i "$MELLOW_WEBKIT" --version >/dev/null; then
                echo 'WebKit needs the WebKitGTK 6.0 runtime, version 2.54.6 or later. Run without --webkit to use the other engines.' >&2
                exit 1
            fi
            ;;
        *) break ;;
    esac
    shift
done
# A desktop entry calls this mode with either no URL (app menu) or one
# URL. Keep the optional field out of both option parsers, even on failure.
if [[ ${1:-} == --desktop-link ]]; then
    case "$#" in
        1) exec "$root/mellow-desktop" ;;
        2) exec "$root/mellow-desktop" --preview "$2" ;;
        *) exit 2 ;;
    esac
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
