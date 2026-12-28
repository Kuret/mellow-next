#!/usr/bin/env bash
# Build one local image per architecture. No registry access is needed.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
case "${1:-}" in
    x86_64) arch=amd64 ;;
    aarch64) arch=arm64 ;;
    *) echo "Use relay-image.sh x86_64 or relay-image.sh aarch64." >&2; exit 2 ;;
esac
scripts/relay-static.sh "$1"
dist=${MELLOW_DIST:-"$PWD/target/dist"}
mkdir -p "$dist"
stage=$(mktemp -d "$dist/relay-image.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
context="$stage/context"
archive="Mellow-Next-Relay-Docker-$arch.tar.gz"
bin="${CARGO_TARGET_DIR:-target}/$1-unknown-linux-musl/release"
mkdir -p "$context/rootfs/data"
cp crates/relay/Dockerfile "$context/"
install -m 555 "$bin/mellow-relay" "$context/mellow-relay"
epoch=${SOURCE_DATE_EPOCH:-0}
touch -d "@$epoch" "$context"/{mellow-relay,rootfs/data,rootfs}
image="mellow-next-relay:preview-$arch"
docker buildx build --platform "linux/$arch" --network none \
    --build-arg "SOURCE_DATE_EPOCH=$epoch" --provenance=false --sbom=false \
    --tag "$image" --load "$context"
[[ $(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$image") == "linux/$arch" ]]
docker image save "$image" | gzip -n >"$stage/$archive"
gzip -t "$stage/$archive"
mv "$stage/$archive" "$dist/$archive"
sha256sum "$dist/$archive"
