#!/usr/bin/env bash
# Tier 0. Check the same native file on 64-bit Rust and in the actual Gecko
# extension. The runner compares every verdict and refuses a damaged index.
set -euo pipefail
root="$(cd "$(dirname "$0")/../../.." && pwd)"
extension="${MELLOW_PARITY_RUNNER:-$root/helpers/blocker-extension}"
pages="$(realpath "${1:-$root/crates/host/tests/corpus/pages}")"
export TMPDIR="${TMPDIR:-/var/tmp}"
cd "$extension"
cargo build --locked -j 4 --release --lib --target wasm32-unknown-unknown
cargo build --locked -j 4 --release --bin fixture
node parity.mjs "$pages" "$root"/crates/blocking/data/{easylist,easyprivacy}.txt.gz
