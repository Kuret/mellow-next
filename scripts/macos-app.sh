#!/usr/bin/env bash
# Produce a private, local test app. Run via desktop-lab.sh to include Chromium.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $(uname -s) != Darwin ]]; then
    echo "Build the Mac app on macOS with Xcode." >&2
    exit 1
fi

export MACOSX_DEPLOYMENT_TARGET=${MACOSX_DEPLOYMENT_TARGET:-14.0}
cargo build --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay
mkdir -p target/dist
build=$(mktemp -d "$PWD/target/dist/mac.XXXXXXXX")
app="$build/Mellow Next.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources" "$contents/Resources/Credits"
cp artwork/lucide/LICENSE "$contents/Resources/Credits/lucide-license.txt"
cp crates/address/data/adaway.txt crates/blocking/data/{NOTICE.txt,MPL-2.0.txt,easylist.txt.gz,easyprivacy.txt.gz} "$contents/Resources/Credits/"
cp target/release/mellow-{desktop,lab,relay} "$contents/MacOS/"
cp artwork/Info.plist "$contents/Info.plist"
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
    for child in "$nested"/Contents/Frameworks/*.app; do
        codesign --force --sign - "$child"
    done
    codesign --force --sign - "$nested"
fi
# Local ad hoc signatures only. Verify each layer before handing over the app.
for tool in mellow-lab mellow-relay; do
    codesign --force --sign - "$contents/MacOS/$tool"
done
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
printf 'Local Mac test build at %s\n' "$app"
