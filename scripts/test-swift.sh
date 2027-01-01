#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Android's test peer builds a different set of exports in target/debug.
host="$PWD/target/swift-smoke/host"
cargo build --locked --target-dir "$host" -p mellow-session -p mellow-bindgen --features mellow-session/apple-webkit
case "$(uname -s)" in
  Linux) library=libmellow_session.so ;;
  Darwin) library=libmellow_session.dylib ;;
  *) exit 1 ;;
esac
out=target/swift-smoke
"$host/debug/mellow-bindgen" generate --library "$host/debug/$library" --language swift --out-dir "$out" --no-format
swiftc -D MELLOW_SITE_CHECK "$out/MellowCore.swift" ios/MellowNext/{LoadedPane,Browsing,SiteIcons,SiteDataCheck,SiteCheckStore,DeviceSetup,TabPosition,FileDownload,UploadCopies,SiteUpload,SiteQuestion,SiteCapture,AddressTransfers,WebPolicy,ZenTransfer,SpaceAccess,IncomingLink,AppleProfile,LocalTabCopy,PageFilters}.swift ios/Tests/{Smoke,TestBrowsing}.swift -o "$out/smoke" \
  -Xcc "-fmodule-map-file=$PWD/$out/MellowCoreFFI.modulemap" -L "$host/debug" -lmellow_session \
  -Xlinker -rpath -Xlinker "$host/debug"
tmp=$(mktemp -d "$PWD/$out/files-XXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
TMPDIR="$tmp" "$out/smoke"
TMPDIR="$tmp" "$out/smoke" --save-sites "$tmp"
TMPDIR="$tmp" "$out/smoke" --reopen-sites "$tmp"
