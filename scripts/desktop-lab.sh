#!/usr/bin/env bash
# Optional real-engine checks. The ordinary desktop build has no CEF dependency.
set -euo pipefail
cd "$(dirname "$0")/.."
root="$PWD/target/cef"
system=$(uname -s)
(
    export CARGO_TARGET_DIR="$root" CEF_PATH="${CEF_PATH:-$root/sdk}"
    cd helpers/cef
    case "$system" in
        Linux)
            cargo build --locked --bin mellowcef
            ;;
        Darwin)
            mkdir -p "$root/bundle"
            cargo install --locked --root "$root/tools" --debug --version '=158.1.1' cef --bin bundle-cef-app
            cargo build --locked --bins
            "$root/tools/bin/bundle-cef-app" mellowcef -o "$root/bundle" -i app.mellownext.lab.cef
            ;;
        *) echo "Use desktop-lab.ps1 on Windows." >&2; exit 1 ;;
    esac
)
if [[ $# -eq 0 ]]; then
    set -- cargo run --locked -p mellow-desktop
fi
if [[ $system == Linux ]]; then
    export MELLOW_CEF_OSR="$root/debug/mellowcef"
    gecko="$PWD/target/gecko-build/linux/dist/firefox/firefox"
    if [[ -z ${MELLOW_GECKO:-} && -x $gecko ]]; then
        export MELLOW_GECKO="$gecko"
    fi
    exec scripts/linux-engines.sh "$@"
fi
export MELLOW_CEF_OSR="$root/bundle/mellowcef.app/Contents/MacOS/mellowcef"
test -x "$MELLOW_CEF_OSR"
exec "$@"
