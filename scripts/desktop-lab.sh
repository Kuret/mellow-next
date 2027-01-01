#!/usr/bin/env bash
# Optional real-engine checks. The ordinary desktop build has no CEF dependency.
set -euo pipefail
start=$PWD
# Without links. The Mac helper refuses to start from a path that has one.
cd -P "$(dirname "$0")/.."
root="$PWD/target/cef"
system=$(uname -s)
if [[ $system == Darwin ]]; then
    # Paths can be relative to the directory this was started from.
    if [[ -n ${MELLOW_MACOS_UBO_WORK:-} ]]; then
        MELLOW_MACOS_UBO_WORK=$(cd "$start" && cd "$MELLOW_MACOS_UBO_WORK" && pwd -P)
    fi
    if [[ -n ${MELLOW_UBO_EXTENSION:-} && $MELLOW_UBO_EXTENSION != /* ]]; then
        MELLOW_UBO_EXTENSION="$start/$MELLOW_UBO_EXTENSION"
    fi
    mkdir -p "$root"
    bundle=$(mktemp -d "$root/mac.XXXXXXXX")
    # A Mac has Bash 3.2. If it can't parse this script, it stops halfway and
    # takes its exit status from the trap. Only the last line sets "finished".
    finished=
    finish() {
        local status=$?
        rm -rf "$bundle"
        [[ -n $finished || $status != 0 ]] || exit 1
    }
    trap finish EXIT
    export MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET:-14.0}
fi
(
    export CARGO_TARGET_DIR="$root" CEF_PATH="${CEF_PATH:-$root/sdk}"
    cd helpers/cef
    case "$system" in
        Linux)
            cargo build --locked --bin mellowcef
            ;;
        Darwin)
            # Bash 3.2 on a Mac treats an empty array as unset.
            build=(build --locked --release --bins --message-format=json-render-diagnostics)
            pack=("$bundle")
            if [[ -n ${MELLOW_MACOS_UBO_WORK:-} ]]; then
                build+=(--features experimental-ubo)
                pack+=(--ubo-work "$MELLOW_MACOS_UBO_WORK")
            elif [[ ${MELLOW_MACOS_UBO_FIXTURE:-0} == 1 ]]; then
                build+=(--features experimental-ubo)
                pack+=(--ubo-fixture)
            fi
            if [[ -n ${MELLOW_UBO_EXTENSION:-} && ${#pack[@]} -gt 1 ]]; then
                pack+=(--ubo-extension "$MELLOW_UBO_EXTENSION")
            fi
            cargo "${build[@]}" | python3 ../../scripts/macos-cef.py "${pack[@]}"
            ;;
        *) echo "Use desktop-lab.ps1 on Windows." >&2; exit 1 ;;
    esac
)
if [[ $# -eq 0 ]]; then
    set -- cargo run --locked -p mellow-desktop
fi
if [[ $system == Linux ]]; then
    export MELLOW_CEF_OSR="$root/debug/mellowcef"
    # The browser prefers the patched runtime with uBlock Origin if you built
    # it. Set MELLOW_CEF_UBO to an empty value to run stock Chromium instead.
    patched="$PWD/target/cef-ubo/bundle/mellowcef"
    if [[ -z ${MELLOW_CEF_UBO+set} && -x $patched ]]; then
        export MELLOW_CEF_UBO="$patched"
    fi
    gecko="$PWD/target/gecko-build/linux/dist/firefox/firefox"
    if [[ -z ${MELLOW_GECKO:-} && -x $gecko ]]; then
        export MELLOW_GECKO="$gecko"
    fi
    exec scripts/linux-engines.sh "$@"
fi
helper="$bundle/mellowcef.app/Contents/MacOS/mellowcef"
test -x "$helper"
if [[ -n ${MELLOW_MACOS_UBO_WORK:-} || ${MELLOW_MACOS_UBO_FIXTURE:-0} == 1 ]]; then
    export MELLOW_CEF_UBO="$helper"
    unset MELLOW_CEF_OSR
else
    export MELLOW_CEF_OSR="$helper"
    unset MELLOW_CEF_UBO
fi
"$@"
finished=1
