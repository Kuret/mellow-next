#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Prefer the system xcrun shims over Xcode's bare toolchain executables.
export PATH="$HOME/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin:$PATH"
# Rust invokes macOS build scripts as well as an iOS compiler. Let the
# target triple select the SDK and compiler for each invocation.
unset SDKROOT MACOSX_DEPLOYMENT_TARGET CC CXX LD AR TOOLCHAINS

case "$PLATFORM_NAME" in
  iphoneos) triple=aarch64-apple-ios ;;
  iphonesimulator)
    case "$ARCHS" in
      arm64) triple=aarch64-apple-ios-sim ;;
      x86_64) triple=x86_64-apple-ios ;;
      *) echo "Select one simulator architecture." >&2; exit 1 ;;
    esac ;;
  *) echo "Select an iOS device or simulator." >&2; exit 1 ;;
esac
out="target/generated/ios"
(
  unset IPHONEOS_DEPLOYMENT_TARGET
  SDKROOT=$(xcrun --sdk macosx --show-sdk-path)
  export SDKROOT
  export CARGO_TARGET_DIR="$PWD/target/swift-smoke/host"
  cargo build --locked -p mellow-session -p mellow-bindgen --features mellow-session/apple-webkit
  "$CARGO_TARGET_DIR/debug/mellow-bindgen" generate --library "$CARGO_TARGET_DIR/debug/libmellow_session.dylib" \
    --language swift --out-dir "$out" --no-format
  cp "$out/MellowCoreFFI.modulemap" "$out/module.modulemap"
)
cargo rustc --release --locked -p mellow-session --features apple-webkit --target "$triple" --crate-type staticlib
cp "target/$triple/release/libmellow_session.a" "$BUILT_PRODUCTS_DIR/libmellow_session.a"
