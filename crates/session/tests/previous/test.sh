#!/usr/bin/env bash
# Run the client of an earlier commit against this one, over a real relay.
# The default is the last commit that knew no blocker settings.
#
#   crates/session/tests/previous/test.sh [COMMIT]
set -euo pipefail
cd "$(dirname "$0")/../../../.."
commit=$(git rev-parse --verify "${1:-b701bbdd}^{commit}")
work=${MELLOW_PREVIOUS_WORK:-/var/tmp/mellow-previous}/$commit
client=$work/target/debug/examples/previous_client
source=$work/crates/session/examples/previous_client.rs
driver=crates/session/tests/previous/client.rs
if [[ ! -x $client ]] || ! cmp -s "$driver" "$source"; then
    mkdir -p "$work"
    git archive "$commit" | tar x -C "$work"
    mkdir -p "${source%/*}"
    cp "$driver" "$source"
    (cd "$work" && cargo build --locked -j "${JOBS:-4}" -p mellow-session --example previous_client)
fi
export MELLOW_PREVIOUS_CLIENT=$client
cargo test --locked -j "${JOBS:-4}" -p mellow-sync --test devices previous:: -- --ignored
cargo test --locked -j "${JOBS:-4}" -p mellow-session --test previous -- --ignored
