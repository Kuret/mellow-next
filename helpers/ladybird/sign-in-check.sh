#!/usr/bin/env bash
# Run the Ladybird adapter's sign-in tests against a built runtime. The
# tests use a made-up site and made-up values on loopback, in a sandbox
# without the network, a profile or the home directory.
#
#   helpers/ladybird/sign-in-check.sh [D]        the snapshot with Mellow's patches, built
#                                                in this checkout or in D
#   helpers/ladybird/sign-in-check.sh --stock D  an unpatched build in D, which must refuse
set -euo pipefail
cd "$(dirname "$0")/../.."
repo=$PWD
for tool in bwrap cargo jq openssl python3 timeout; do
    command -v "$tool" >/dev/null || { echo "Missing tool: $tool" >&2; exit 1; }
done
tests=(--skip a_stock_runtime)
case "$#:${1:-}" in
    0:)
        revision=$(jq -er .snapshot.revision helpers/ladybird/pins.json)
        build="$repo/target/ladybird/$revision/src/Build/release"
        ;;
    2:--stock)
        build=$(realpath "$2")
        tests=(--exact a_stock_runtime_refuses_and_keeps_working)
        ;;
    1:--*)
        echo 'Usage: helpers/ladybird/sign-in-check.sh [BUILD | --stock BUILD]' >&2
        exit 2
        ;;
    1:*)
        build=$(realpath "$1")
        ;;
    *)
        echo 'Usage: helpers/ladybird/sign-in-check.sh [BUILD | --stock BUILD]' >&2
        exit 2
        ;;
esac
test -x "$build/bin/ladybird" || { echo "No Ladybird in $build. Run scripts/ladybird-lab.sh --snapshot first." >&2; exit 1; }
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
cargo test --locked -p mellow-ladybird-browser --test sign_in --no-run --message-format=json >"$stage/build.json"
testbin=$(jq -r 'select(.target.name=="sign_in" and .executable)|.executable' "$stage/build.json")
test -x "$testbin"
# The test starts the adapter from the folder that cargo built it in.
adapter=$(dirname "$testbin")
until [[ -f $adapter/mellow-ladybird-browser || $adapter == / ]]; do
    adapter=$(dirname "$adapter")
done
test -x "$adapter/mellow-ladybird-browser"
runtime=()
for sub in bin lib libexec share vcpkg_installed/x64-linux-dynamic/lib; do
    runtime+=(--ro-bind "$build/$sub" "$build/$sub")
done
ulimit -c 0
timeout -k 2s 600s bwrap --die-with-parent --new-session --unshare-all --clearenv \
    --setenv PATH /usr/bin --setenv LANG C.UTF-8 --setenv HOME /tmp --setenv XDG_RUNTIME_DIR /tmp --setenv TMPDIR /tmp \
    --setenv MELLOW_LADYBIRD_RUNTIME "$build/bin/ladybird" \
    --ro-bind /usr /usr --ro-bind /bin /bin --ro-bind /lib /lib --ro-bind-try /lib64 /lib64 \
    --ro-bind "$repo/helpers/ladybird/fonts.conf" /etc/fonts/fonts.conf --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache \
    --ro-bind /etc/hosts /etc/hosts --ro-bind-try /etc/nsswitch.conf /etc/nsswitch.conf \
    --ro-bind-try /etc/ssl/openssl.cnf /etc/ssl/openssl.cnf \
    --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /dev/shm \
    "${runtime[@]}" --ro-bind "$adapter" "$adapter" \
    --chdir /tmp -- "$testbin" --nocapture --ignored --test-threads=1 "${tests[@]}"
