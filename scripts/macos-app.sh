#!/usr/bin/env bash
# Produce a private, local test app. Run via desktop-lab.sh to include Chromium.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $(uname -s) != Darwin ]]; then
    echo "Build the Mac app on macOS with Xcode." >&2
    exit 1
fi

export MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET:-14.0}
# The system's Bash 3.2 treats an empty array as unset under nounset.
build_args=(build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay)
if [[ ${MELLOW_WITH_WEBKIT_TABS:-0} == 1 ]]; then
    build_args+=(--features mellow-desktop/mac-webkit-tabs)
elif [[ ${MELLOW_WITH_WEBKIT:-0} == 1 ]]; then
    build_args+=(--features mellow-desktop/mac-webkit)
fi
cargo "${build_args[@]}"
mkdir -p target/dist
build=$(mktemp -d "$PWD/target/dist/mac.XXXXXXXX")
app="$build/Mellow Next.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources" "$contents/Resources/Credits"
cp artwork/lucide/LICENSE "$contents/Resources/Credits/lucide-license.txt"
cp crates/address/data/adaway.txt crates/blocking/data/{NOTICE.txt,MPL-2.0.txt,easylist.txt.gz,easyprivacy.txt.gz} "$contents/Resources/Credits/"
python3 scripts/blocker_files.py "$contents/Resources"
cp target/release/mellow-{desktop,lab,relay} "$contents/MacOS/"
cp artwork/Info.plist "$contents/Info.plist"
if [[ ${MELLOW_WITH_WEBKIT:-0} != 1 && ${MELLOW_WITH_WEBKIT_TABS:-0} != 1 ]]; then
    plutil -remove NSAppTransportSecurity "$contents/Info.plist"
fi
if [[ ${MELLOW_WITH_WEBKIT_TABS:-0} != 1 ]]; then
    plutil -remove MellowWebKitTabs "$contents/Info.plist"
fi
plutil -lint "$contents/Info.plist"

icon=ios/MellowNext/Assets.xcassets/AppIcon.appiconset/Mellow.png
icons="$build/Mellow.iconset"
mkdir "$icons"
for points in 16 32 128 256 512; do
    sips -z "$points" "$points" "$icon" --out "$icons/icon_${points}x${points}.png" >/dev/null
    pixels=$((points * 2))
    sips -z "$pixels" "$pixels" "$icon" --out "$icons/icon_${points}x${points}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$contents/Resources/Mellow.icns"

if [[ -n ${MELLOW_CEF_OSR:-} ]]; then
    bundle=${MELLOW_CEF_OSR%/Contents/MacOS/mellowcef}
    [[ -x "$MELLOW_CEF_OSR" && $bundle == *.app ]] || {
        echo "Choose the executable in a bundled mellowcef.app." >&2
        exit 1
    }
    mkdir -p "$contents/Helpers"
    ditto "$bundle" "$contents/Helpers/mellowcef.app"
    nested="$contents/Helpers/mellowcef.app"
    [[ -x "$nested/Contents/MacOS/mellowcef" ]]
    # The launcher signs Chromium before packaging. Recheck the copied
    # bundle and its nested code before sealing the enclosing app.
    codesign --verify --deep --strict "$nested"
    # Refuse an app whose desktop, helper and framework are from other builds.
    python3 scripts/macos-cef.py --check "$app"
fi
if [[ ${MELLOW_WITH_GECKO:-0} == 1 ]]; then
    verify_gecko_slices() {
        # Some Apple toolchains parse a second architecture as another file.
        lipo "$1" -verify_arch x86_64
        lipo "$1" -verify_arch arm64
    }
    python3 helpers/gecko/build.py macos
    python3 helpers/gecko/build.py macos --copy-macos "$contents"
    nested="$contents/Helpers/Mellow Gecko.app"
    bin="$nested/Contents/MacOS"
    # Sign the leaves before the apps that seal them. The original Mozilla
    # distribution signatures no longer describe our own bundle or resources.
    for library in "$bin"/*.dylib "$bin/XUL" "$bin/crashhelper"; do
        verify_gecko_slices "$library"
        codesign --force --sign - "$library"
    done
    for child in "$bin"/*.app; do
        executable=$(plutil -extract CFBundleExecutable raw "$child/Contents/Info.plist")
        test -x "$child/Contents/MacOS/$executable"
        verify_gecko_slices "$child/Contents/MacOS/$executable"
        codesign --force --sign - "$child"
    done
    test -x "$bin/firefox"
    verify_gecko_slices "$bin/firefox"
    codesign --force --sign - "$nested"
    codesign --verify --deep --strict "$nested"
fi
if [[ ${MELLOW_WITH_PASSWORDS:-0} == 1 ]]; then
    arch=$(lipo -archs "$contents/MacOS/mellow-desktop")
    case "$arch" in
        x86_64) goarch=amd64 ;;
        arm64) goarch=arm64 ;;
        *) exit 1 ;;
    esac
    python3 scripts/password_package.py darwin "$goarch" "$contents"
    helper="$contents/MacOS/mellow-passwords"
    lipo "$helper" -verify_arch "$arch"
    codesign --force --identifier app.mellownext.passwords --sign - "$helper"
    codesign --verify --strict "$helper"
fi
# Local ad hoc signatures only. Verify each layer before handing over the app.
for tool in mellow-lab mellow-relay; do
    codesign --force --sign - "$contents/MacOS/$tool"
done
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
printf 'Local Mac test build at %s\n' "$app"
