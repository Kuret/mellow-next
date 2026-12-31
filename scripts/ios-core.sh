#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
# Use the xcrun shims ahead of Xcode's bare toolchain executables. Keep
# Homebrew's standalone Rust behind any rustup installation on PATH.
export PATH="$HOME/.cargo/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH:/opt/homebrew/bin:/usr/local/bin"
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
# In particular, Intel runners have both /usr/local/bin/cargo and a
# separate rustup toolchain. Only the latter has the installed iOS target.
compiler=$(rustup which rustc)
export PATH="${compiler%/*}:$PATH"
rustc --version
rustup target list --installed | grep -Fx "$triple"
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
