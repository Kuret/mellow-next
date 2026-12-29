#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --locked -p mellow-session -p mellow-bindgen
case "$(uname -s)" in
  Linux) library=libmellow_session.so ;;
  Darwin) library=libmellow_session.dylib ;;
  *) exit 1 ;;
esac
out=target/swift-smoke
target/debug/mellow-bindgen generate --library "target/debug/$library" --language swift --out-dir "$out" --no-format
swiftc -D MELLOW_SITE_CHECK "$out/MellowCore.swift" ios/MellowNext/{LoadedPane,Browsing,SiteIcons,SiteDataCheck,SiteCheckStore,DeviceSetup,TabPosition,FileDownload,UploadCopies,SiteUpload,SiteQuestion,SiteCapture,AddressTransfers,WebPolicy,ZenTransfer,SpaceAccess,IncomingLink,LocalTabCopy}.swift ios/Tests/{Smoke,TestBrowsing}.swift -o "$out/smoke" \
  -Xcc "-fmodule-map-file=$PWD/$out/MellowCoreFFI.modulemap" -L target/debug -lmellow_session \
  -Xlinker -rpath -Xlinker "$PWD/target/debug"
tmp=$(mktemp -d "$PWD/$out/files-XXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
TMPDIR="$tmp" "$out/smoke"
TMPDIR="$tmp" "$out/smoke" --save-sites "$tmp"
TMPDIR="$tmp" "$out/smoke" --reopen-sites "$tmp"
