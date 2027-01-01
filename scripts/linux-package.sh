#!/usr/bin/env bash
# Build the portable Linux archive using the same inputs as the engine tests.
set -euo pipefail
cd "$(dirname "$0")/.."
bin=target/release
desktop=(-p mellow-desktop -p mellow-lab -p mellow-relay)
if [[ -n ${MELLOW_CHROMIUM_UBO_WORK:-} ]]; then
    desktop+=(--features mellow-desktop/bundled-ubo)
fi
gecko=(python3 helpers/gecko/build.py linux)
if [[ ${MELLOW_GECKO_AUDIO:-0} == 1 ]]; then
    gecko=(python3 helpers/gecko/compositor.py linux --audio)
fi
if [[ -n ${MELLOW_LINUX_COMPAT_ROOT:-} ]]; then
    bin=target/linux-compat/bin/release
    if [[ ${MELLOW_GECKO_AUDIO:-0} == 1 ]]; then
        gecko+=(--linux-compat)
    fi
fi
if [[ ${1:-} != --stage ]]; then
    if [[ -n ${MELLOW_LINUX_COMPAT_ROOT:-} ]]; then
        scripts/linux-baseline.sh "$MELLOW_LINUX_COMPAT_ROOT"
    else
        cargo build --locked --release "${desktop[@]}"
        cargo build --locked --release -p mellow-sync --features restore --bin mellow-rescue
    fi
    if [[ -z ${MELLOW_CHROMIUM_UBO_WORK:-} ]]; then
        CARGO_TARGET_DIR="$PWD/target/cef" CEF_PATH="${CEF_PATH:-$PWD/target/cef/sdk}" \
            cargo build --manifest-path helpers/cef/Cargo.toml --locked --release --bin mellowcef
    fi
    if [[ ${MELLOW_WITH_GECKO:-1} == 1 ]]; then
        "${gecko[@]}"
    fi
    if [[ ${MELLOW_WITH_WEBKIT:-0} == 1 ]]; then
        scripts/webkit-lab.sh --release
    fi
    exec scripts/linux-engines.sh scripts/linux-package.sh --stage
fi

umask 077
dist=${MELLOW_DIST:-"$PWD/target/dist"}
mkdir -p "$dist"
stage=$(mktemp -d "$dist/stage.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
app="$stage/Mellow-Next"
mkdir -p "$app/credits"
if [[ ${MELLOW_WITH_GECKO:-1} == 1 ]]; then
    "${gecko[@]}" --copy-linux "$app"
fi
if [[ ${MELLOW_WITH_WEBKIT:-0} == 1 ]]; then
    # Link against the distribution's WebKitGTK. Only the Mellow
    # executable and the native rules compiled for it go in the package.
    mkdir "$app/webkit"
    cp target/webkit/release/mellow-webkit "$app/webkit/"
    "$app/webkit/mellow-webkit" --compile-filters "$app/webkit/webkit-filters"
fi
cp artwork/lucide/LICENSE "$app/credits/lucide-license.txt"
cp vendor/gpui_renderer_wgpu/LICENSE-APACHE "$app/credits/gpui-renderer-wgpu.txt"
cp vendor/gpui_platform_linux/LICENSE-APACHE "$app/credits/gpui-linux.txt"
cp crates/address/data/adaway.txt crates/blocking/data/{NOTICE.txt,MPL-2.0.txt,easylist.txt.gz,easyprivacy.txt.gz} "$app/credits/"
cp "$bin"/mellow-{desktop,lab,relay,rescue} "$app/"
cp scripts/linux-launch.sh "$app/Mellow-Next"
cp artwork/dusk.svg "$app/mellow-next.svg"
cp scripts/mellow-sync docs/PERSONAL-SYNC.md "$app/"
cp scripts/firefox-policy.py "$app/"
firefox=$(dirname "$MELLOW_FIREFOX")
cp -a "$firefox" "$app/firefox"
cp "$firefox/../ublock.xpi" "$app/"
if [[ -n ${MELLOW_CHROMIUM_UBO_WORK:-} ]]; then
    # Stage only the pinned runtime and extension, never a developer's
    # working directory. Every Chromium page uses this one runtime.
    opt=(--work "$MELLOW_CHROMIUM_UBO_WORK" --destination "$app/cef-ubo")
    if [[ -n ${MELLOW_CHROMIUM_UBO_ARCHIVE:-} ]]; then
        opt+=(--archive "$MELLOW_CHROMIUM_UBO_ARCHIVE")
    fi
    python3 -B helpers/cef/experimental/bundle.py "${opt[@]}"
    cp helpers/cef/experimental/{NOTICE.txt,ublock-origin.patch,sources.json,args.gn} "$app/cef-ubo/"
else
    # A development build without the patched runtime. Its one Chromium is
    # stock CEF with the built-in blocker.
    cef=$(dirname "$MELLOW_CEF")
    mkdir "$app/cef"
    cp "$cef/../LICENSE.txt" "$cef/../CREDITS.html" "$app/cef/"
    cp -a "$cef"/{chrome-sandbox,*.pak,*.dat,*.bin,libvk_swiftshader.so,libvulkan.so.1,vk_swiftshader_icd.json,locales} "$app/cef/"
    cp target/cef/release/mellowcef "$app/cef/"
    cmp "$cef/libcef.so" target/cef/release/libcef.so
    strip --strip-debug -o "$app/cef/libcef.so" "$cef/libcef.so"
fi
if [[ -n ${MELLOW_LINUX_COMPAT_ROOT:-} ]]; then
    python3 scripts/linux-runtime.py "$app"
fi
archive=Mellow-Next-Linux-x64.tar.gz
tar -C "$stage" -cf - Mellow-Next | gzip -2 >"$stage/$archive"
gzip -t "$stage/$archive"
# With --stage, the desktop or the helper can be from an earlier build.
python3 scripts/release_linux.py "$stage/$archive"
mv "$stage/$archive" "$dist/$archive"
printf 'Linux test build at %s/%s\n' "$dist" "$archive"
