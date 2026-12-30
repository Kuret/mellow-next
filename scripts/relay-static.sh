#!/usr/bin/env bash
# Cross-build the Linux commands with bundled SQLite and AWS-LC.
set -euo pipefail
cd "$(dirname "$0")/.."
export MELLOW_CPU=${1:-}
case "$MELLOW_CPU" in
    x86_64) machine='Advanced Micro Devices X86-64' ;;
    aarch64) machine='AArch64' ;;
    *) echo "Use relay-static.sh x86_64 or relay-static.sh aarch64." >&2; exit 2 ;;
esac
export LC_ALL=C
triple="${MELLOW_CPU}_unknown_linux_musl"
target="$MELLOW_CPU-unknown-linux-musl"
export "CC_$triple=$PWD/scripts/relay-zig" "AR_$triple=llvm-ar"
export "CFLAGS_$triple=-fno-sanitize=undefined"
export "CARGO_TARGET_${triple^^}_LINKER=rust-lld"
cargo build --locked --release --target "$target" \
    -p mellow-relay -p mellow-sync --features mellow-sync/restore \
    --bin mellow-relay --bin mellow-rescue
# Keep update dependencies out of the service and its container image.
cargo build --locked --release --target "$target" -p mellow-update --bin mellow-relay-update
for file in "${CARGO_TARGET_DIR:-target}/$target/release"/mellow-{relay,rescue,relay-update}; do
    info=$(readelf --file-header --program-headers --dynamic "$file")
    grep -Eq "Machine:[[:space:]]+$machine$" <<<"$info"
    if grep -Eq 'INTERP|\(NEEDED\)' <<<"$info"; then
        echo "Expected a static Linux executable." >&2
        exit 1
    fi
    sha256sum "$file"
done
