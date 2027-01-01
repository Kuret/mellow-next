#!/usr/bin/env bash
# Optional real-engine checks. The ordinary desktop build has no CEF dependency.
set -euo pipefail
cd "$(dirname "$0")/.."
root="$PWD/target/cef"
system=$(uname -s)
if [[ $system == Darwin ]]; then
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
            cargo build --locked --release --bins --message-format=json-render-diagnostics |
                python3 ../../scripts/macos-cef.py "$bundle"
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
export MELLOW_CEF_OSR="$bundle/mellowcef.app/Contents/MacOS/mellowcef"
test -x "$MELLOW_CEF_OSR"
"$@"
finished=1
