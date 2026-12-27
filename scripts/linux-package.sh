#!/usr/bin/env bash
# Build the portable Linux archive using the same inputs as the engine tests.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${1:-} != --stage ]]; then
    cargo build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay
    CARGO_TARGET_DIR="$PWD/target/cef" CEF_PATH="${CEF_PATH:-$PWD/target/cef/sdk}" \
        cargo build --manifest-path helpers/cef/Cargo.toml --locked --release --bin mellowcef
    exec scripts/linux-engines.sh scripts/linux-package.sh --stage
fi

umask 077
mkdir -p target/dist
stage=$(mktemp -d "$PWD/target/dist/stage.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
app="$stage/Mellow-Next"
mkdir -p "$app/cef" "$app/credits"
cp artwork/lucide/LICENSE "$app/credits/lucide-license.txt"
cp crates/address/data/adaway.txt crates/blocking/data/{NOTICE.txt,MPL-2.0.txt,easylist.txt.gz,easyprivacy.txt.gz} "$app/credits/"
cp target/release/mellow-{desktop,lab,relay} "$app/"
cp scripts/linux-launch.sh "$app/Mellow-Next"
cp scripts/firefox-policy.py "$app/"
firefox=$(dirname "$MELLOW_FIREFOX")
cef=$(dirname "$MELLOW_CEF")
cp -a "$firefox" "$app/firefox"
cp "$firefox/../ublock.xpi" "$app/"
cp "$cef/../LICENSE.txt" "$cef/../CREDITS.html" "$app/cef/"
cp -a "$cef"/{cefsimple,chrome-sandbox,*.pak,*.dat,*.bin,libvk_swiftshader.so,libvulkan.so.1,vk_swiftshader_icd.json,locales} "$app/cef/"
cp target/cef/release/mellowcef "$app/cef/"
cmp "$cef/libcef.so" target/cef/release/libcef.so
strip --strip-debug -o "$app/cef/libcef.so" "$cef/libcef.so"
archive=Mellow-Next-Linux-x64.tar.gz
tar -C "$stage" -cf - Mellow-Next | gzip -2 >"$stage/$archive"
gzip -t "$stage/$archive"
mv "$stage/$archive" "target/dist/$archive"
printf 'Linux test build at %s/target/dist/%s\n' "$PWD" "$archive"
