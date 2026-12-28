#!/usr/bin/env bash
# Build the optional helper against the distribution's WebKitGTK 6.0.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
if [[ $(uname -s) != Linux ]] || ! pkg-config --atleast-version=2.54.6 webkitgtk-6.0; then
    echo 'Install the WebKitGTK 6.0 development package, version 2.54.6 or later, on Linux.' >&2
    exit 1
fi
root="$PWD/target/webkit"
case "$#:$*" in
    0:) profile=debug ;;
    1:--release) profile=release ;;
    *) echo 'Usage: scripts/webkit-lab.sh [--release]' >&2; exit 2 ;;
esac
(
    cd helpers/webkit
    export CARGO_TARGET_DIR="$root"
    if [[ $profile == release ]]; then
        cargo build --locked --release
    else
        cargo build --locked
        cargo test --locked
    fi
)
export MELLOW_WEBKIT="$root/$profile/mellow-webkit"
"$MELLOW_WEBKIT" --version
stage=$(mktemp -d "$root/.filters.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
"$MELLOW_WEBKIT" --compile-filters "$stage/webkit-filters"
# Install a complete filter before publishing it. Keep an older list
# usable by helpers whose build was still running during this upgrade.
mkdir -p "$root/$profile/webkit-filters"
mv "$stage/webkit-filters/"* "$root/$profile/webkit-filters/"
if [[ $profile == debug ]]; then
    cargo test --locked -p mellow-blocking --features webkit
    cargo test --locked -p mellow-host --features webkit-tests --test web -- webkit:: --ignored --test-threads=2
fi
