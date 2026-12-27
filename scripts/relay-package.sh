#!/usr/bin/env bash
# Standalone personal relay. Never include an address or a state directory.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
[[ $(uname -sm) == 'Linux x86_64' ]] || { echo "Build this package on x64 Linux." >&2; exit 1; }
cargo build --locked --release -p mellow-relay
cargo build --locked --release -p mellow-sync --features restore --bin mellow-rescue
dist=${MELLOW_DIST:-"$PWD/target/dist"}
mkdir -p "$dist"
stage=$(mktemp -d "$dist/relay-stage.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
name=Mellow-Next-Relay
archive="$name-Linux-x64.tar.gz"
mkdir "$stage/$name"
install -m 700 target/release/mellow-relay target/release/mellow-rescue scripts/mellow-sync "$stage/$name"
install -m 600 docs/PERSONAL-SYNC.md "$stage/$name"
tar -C "$stage" --owner=0 --group=0 -cf - "$name" | gzip -n >"$stage/$archive"
gzip -t "$stage/$archive"
mv "$stage/$archive" "$dist/$archive"
sha256sum "$dist/$archive"
