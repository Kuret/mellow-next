#!/usr/bin/env bash
# Build the Windows x64 preview on Linux. Signing and a native Windows run
# are separate checks. No Wine prefix or existing installation is modified.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
target=x86_64-pc-windows-gnullvm
fixture=0
case "$*" in
    --ubo-fixture) fixture=1 ;;
    "") ;;
    *) echo "Usage: scripts/windows-cross.sh [--ubo-fixture]" >&2; exit 2 ;;
esac
export CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang
export CC_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-clang
export CXX_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-clang++
export AR_x86_64_pc_windows_gnullvm=llvm-ar
command -v "$CC_x86_64_pc_windows_gnullvm" >/dev/null
if (( ! fixture )); then
    : "${GPUI_SHADERS_DIR:?Set GPUI_SHADERS_DIR to the directory of 16 release GPUI .cso files.}"
    export GPUI_SHADERS_DIR
    GPUI_SHADERS_DIR=$(realpath -e "$GPUI_SHADERS_DIR")
    dist=${MELLOW_DIST:-"$PWD/target/dist"}
    packages=(-p mellow-desktop)
    options=(--shaders "$GPUI_SHADERS_DIR")
    if [[ -n ${MELLOW_TRIAL:-} ]]; then
        options+=(--trial)
    else
        packages+=(-p mellow-lab -p mellow-relay)
    fi
    personal=1
    if [[ -n ${MELLOW_TRIAL:-} || -n ${MELLOW_RELEASE_CHANNEL:-} ]]; then
        personal=0
    fi
    if [[ ${MELLOW_WITH_LADYBIRD:-$personal} == 1 ]]; then
        if (( ! personal )); then
            echo 'Ladybird is only available in a personal Windows build.' >&2
            exit 2
        fi
        packages+=(-p mellow-ladybird-browser --features mellow-desktop/windows-ladybird)
        runtime=${MELLOW_LADYBIRD_DIR:-"$PWD/target/windows-ladybird/2026.53.0"}
        if [[ ! -d $runtime ]]; then
            fetch=(--extract-linux "$runtime")
            if [[ -n ${MELLOW_LADYBIRD_INSTALLER:-} ]]; then
                fetch+=(--installer "$MELLOW_LADYBIRD_INSTALLER")
            fi
            python3 scripts/windows-ladybird.py "${fetch[@]}"
        fi
        options+=(--ladybird "$runtime")
    fi
    if [[ -n ${MELLOW_WINDOWS_UBO_WORK:-} ]]; then
        packages+=(--features mellow-desktop/bundled-ubo)
        options+=(--ubo-work "$MELLOW_WINDOWS_UBO_WORK")
        if [[ -n ${MELLOW_UBO_EXTENSION:-} ]]; then
            options+=(--ubo-extension "$MELLOW_UBO_EXTENSION")
        fi
    fi
    if [[ ${MELLOW_WITH_GECKO:-1} == 1 ]]; then
        python3 helpers/gecko/build.py windows
        options+=(--gecko "$PWD/target/gecko-build/windows/dist/firefox")
    fi
    export CARGO_TARGET_DIR="$PWD/target"
    cargo build --target "$target" --release --locked "${packages[@]}"
fi

root="$PWD/target/windows-cef"
mkdir -p "$root"
work=$(mktemp -d "$root/stage.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
hash=023833365c59078555fc083642083dfdd047213bc91f2fbf54074089bfc3e9af
url='https://cef-builds.spotifycdn.com/cef_binary_158.0.7%2Bg8900448%2Bchromium-158.0.8127.108_windows64_minimal.tar.bz2'
archive="$root/$hash.tar.bz2"
if [[ ! -f $archive ]]; then
    if [[ -n ${MELLOW_WINDOWS_CEF_ARCHIVE:-} ]]; then
        cp --reflink=auto "$MELLOW_WINDOWS_CEF_ARCHIVE" "$work/sdk.tbz"
    else
        curl --fail --show-error --silent --location --retry 2 --proto '=https' --proto-redir '=https' \
            "$url" --output "$work/sdk.tbz"
    fi
    printf '%s  %s\n' "$hash" "$work/sdk.tbz" | sha256sum --check
    mv "$work/sdk.tbz" "$archive"
fi
printf '%s  %s\n' "$hash" "$archive" | sha256sum --check
sdk="$work/sdk"
bundle="$work/bundle"
mkdir "$sdk" "$bundle"
tar -xf "$archive" --no-same-owner --strip-components=1 -C "$sdk"

# cef/dox skips the build script's host SDK discovery. Use the pinned
# import library and keep the sandbox feature and real bootstrap enabled.
manifest=helpers/cef/Cargo.toml
build_cef_library() {
    CARGO_TARGET_DIR="$1" cargo rustc --release --locked --manifest-path "$manifest" \
        --lib --features "$2" --target "$target" -- -L "native=$sdk/Release" -l dylib=libcef
}
if (( fixture )) || [[ -n ${MELLOW_WINDOWS_UBO_WORK:-} ]]; then
    # This feature changes the helper. Keep its Cargo output separate.
    helper="$PWD/target/cef-ubo-helper"
    build_cef_library "$helper" cef/dox,experimental-ubo
    dll="$helper/$target/release/mellowcef.dll"
    if (( fixture )); then
        printf '%s\n' "$dll"
        exit 0
    fi
    options+=(--ubo-helper "$dll")
fi
crate=$(cargo metadata --format-version 1 --filter-platform "$target" --locked --manifest-path "$manifest" \
    | jq -er '.packages[] | select(.name == "cef") | .manifest_path')
cp "$(dirname "$crate")/src/build_util/win/cef-app.exe.manifest" "$bundle/mellowcef.exe.manifest"
if [[ -z ${MELLOW_WINDOWS_UBO_WORK:-} ]]; then
    # Without the patched runtime this is a development build. Its one
    # Chromium is stock CEF with the built-in blocker.
    export CARGO_TARGET_DIR="$PWD/target/cef"
    build_cef_library "$CARGO_TARGET_DIR" cef/dox
    cp -al "$sdk"/{Release,Resources}/. "$bundle/"
    cp "$sdk/Release/bootstrap.exe" "$bundle/mellowcef.exe"
    cp "$CARGO_TARGET_DIR/$target/release/mellowcef.dll" "$bundle/"
fi
python3 scripts/windows-zip.py "${options[@]}" "target/$target/release" "$bundle" "$sdk" \
    "$dist/Mellow-Next-Windows.zip"
