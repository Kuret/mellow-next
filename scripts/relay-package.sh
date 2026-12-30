#!/usr/bin/env bash
# Standalone personal relay. Never include an address or a state directory.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
if [[ $# == 0 ]]; then
    [[ $(uname -sm) == 'Linux x86_64' ]] || { echo "Build this package on x64 Linux or use --static." >&2; exit 1; }
    cargo build --locked --release -p mellow-relay
    cargo build --locked --release -p mellow-sync --features restore --bin mellow-rescue
    cargo build --locked --release -p mellow-update --bin mellow-relay-update
    bin="${CARGO_TARGET_DIR:-target}/release"
    arch=x64
elif [[ $# == 2 && $1 == --static ]]; then
    scripts/relay-static.sh "$2"
    bin="${CARGO_TARGET_DIR:-target}/$2-unknown-linux-musl/release"
    if [[ $2 == x86_64 ]]; then arch=x64; else arch=arm64; fi
else
    echo "Usage: relay-package.sh [--static x86_64|aarch64]" >&2
    exit 2
fi
dist=${MELLOW_DIST:-"$PWD/target/dist"}
mkdir -p "$dist"
stage=$(mktemp -d "$dist/relay-stage.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
name=Mellow-Next-Relay
archive="$name-Linux-$arch.tar.gz"
mkdir "$stage/$name"
install -m 700 "$bin/mellow-relay" "$bin/mellow-rescue" "$bin/mellow-relay-update" scripts/mellow-sync "$stage/$name"
install -m 600 docs/PERSONAL-SYNC.md "$stage/$name"
tar --sort=name --mtime="@${SOURCE_DATE_EPOCH:-0}" -C "$stage" --owner=0 --group=0 -cf - "$name" | gzip -n >"$stage/$archive"
gzip -t "$stage/$archive"
mv "$stage/$archive" "$dist/$archive"
sha256sum "$dist/$archive"
