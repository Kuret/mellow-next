#!/usr/bin/env bash
# Called only by test-updates.py with the signed, downloaded lab. The
# browser itself never opens a saved Ladybird profile in this archive.
set -euo pipefail
umask 077
ulimit -c 0
archive=$(realpath -e "$1")
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
tar --zstd --no-same-owner --no-same-permissions -C "$work" -xf "$archive"
kit="$work/Mellow-Ladybird"
(cd "$kit"; sha256sum --quiet --check SHA256SUMS)
pins=helpers/ladybird/pins.json
cmp "$kit/credits/pins.json" "$pins"

# RPATH changes during packaging. The original build IDs stay intact.
build_id() {
    local id
    id=$(LC_ALL=C readelf -n "$1" | awk '/Build ID: / {print $3}')
    [[ $id =~ ^[0-9a-f]{16,128}$ ]] || return 1
    printf '%s\n' "$id"
}

prior="$PWD/target/ladybird/$(jq -er '.previous.revision' "$pins")"
snapshot="$PWD/target/ladybird/$(jq -er '.snapshot.revision' "$pins")"
build="$prior/src/Build/release"
next="$snapshot/src/Build/release"
library=lib/liblagom-web.so.0
old_id=$(build_id "$build/$library")
new_id=$(build_id "$kit/runtime/ladybird/$library")
[[ $old_id != "$new_id" ]]
for file in "$library" bin/mellow-ladybird libexec/ladybird-render; do
    expected=$(build_id "$next/$file")
    actual=$(build_id "$kit/runtime/ladybird/$file")
    [[ $actual == "$expected" ]]
done
printf 'LibWeb %s -> %s\n' "$old_id" "$new_id"

# The window check must run from the verified kit, including
# its patched runner and sandbox, without any build tree paths.
python3 -B scripts/ladybird-site-smoke.py --kit "$kit"
