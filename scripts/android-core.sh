#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
ndk=${ANDROID_NDK_HOME:-"$sdk/ndk/29.0.14206865"}
case "$(uname -s)" in
  Linux) host=linux-x86_64; library=libmellow_session.so ;;
  Darwin) host=darwin-x86_64; library=libmellow_session.dylib ;;
  *) echo "Use a Linux or macOS build host." >&2; exit 1 ;;
esac
export ANDROID_NDK_HOME="$ndk"
export ANDROID_NDK_ROOT="$ndk"
export PATH="$ndk/toolchains/llvm/prebuilt/$host/bin:$PATH"
export CC_x86_64_linux_android=x86_64-linux-android26-clang
export CC_aarch64_linux_android=aarch64-linux-android26-clang
export AR_x86_64_linux_android=llvm-ar
export AR_aarch64_linux_android=llvm-ar
export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$CC_x86_64_linux_android"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"

out=target/generated/android
targets=(x86_64-linux-android:x86_64 aarch64-linux-android:arm64-v8a)
if [[ -n ${MELLOW_TRIAL:-} ]]; then
    out=target/generated/android-pair
    targets=(aarch64-linux-android:arm64-v8a)
elif [[ -n ${MELLOW_RELEASE_BUILD:-} ]]; then
    out=target/generated/android-channel
fi
if [[ ${1:-} != --jni ]]; then
  cargo build --locked -p mellow-session -p mellow-bindgen -p mellow-android-update
  target/debug/mellow-bindgen generate --library "target/debug/${library/mellow_session/mellow_android_update}" --language kotlin --out-dir "$out/kotlin" --no-format
  target/debug/mellow-bindgen generate --library "target/debug/$library" --language kotlin --out-dir "$out/kotlin" --no-format
fi
if [[ ${1:-} == --bindings ]]; then exit 0; fi
command -v "$CC_x86_64_linux_android" >/dev/null || { echo "Install NDK 29 or set ANDROID_NDK_HOME." >&2; exit 1; }
for pair in "${targets[@]}"; do
  target=${pair%:*}
  abi=${pair#*:}
  cargo build --locked --release --target "$target" -p mellow-session
  mkdir -p "$out/jniLibs/$abi"
  cp "target/$target/release/libmellow_session.so" "$out/jniLibs/$abi/"
  if [[ $out == target/generated/android-channel ]]; then
    cargo build --locked --release --target "$target" -p mellow-android-update
    cp "target/$target/release/libmellow_android_update.so" "$out/jniLibs/$abi/"
  fi
done
