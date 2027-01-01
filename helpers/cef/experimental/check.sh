#!/usr/bin/env bash
# Run only disposable profiles. Keep every page inside this network namespace.
set -euo pipefail

cd "$(dirname "$0")/../../.."
helper=$(realpath -e "${MELLOW_CEF_UBO:-target/cef-ubo/bundle/mellowcef}")
test -x "$helper"
bundle=$(dirname "$helper")
test -f "$bundle/mellow-ublock/manifest.json"
stock=$(realpath -e "${MELLOW_CEF_OSR:-target/cef/debug/mellowcef}")
test -x "$stock"
test "$stock" != "$helper"
testbin=$(
    cargo test -p mellow-host --locked --test web --features extension-tests \
        --no-run --message-format=json-render-diagnostics \
        | jq -er 'select(.target.name=="web" and .executable!=null)|.executable'
)
test -x "$testbin"
# The second mount simulates extracting the next release in a new directory.
fixtures=(--ro-bind "$bundle" /tmp/new-engine
    --setenv MELLOW_CEF_REPLACEMENT /tmp/new-engine/mellowcef
    --ro-bind "$(dirname "$stock")" "$(dirname "$stock")"
    --setenv MELLOW_CEF_OSR "$stock")
# The browser_ tests open their pages in the mode of an ordinary tab.
suites=(chromium_ubo partitions::browser_ uploads::browser_ downloads::browser_)
if [[ -n ${MELLOW_GECKO:-} ]]; then
    gecko=$(realpath -e "$MELLOW_GECKO")
    test -x "$gecko"
    runtime=$(dirname "$gecko")
    fixtures+=(--ro-bind "$runtime" "$runtime" --setenv MELLOW_GECKO "$gecko")
    suites+=(comparison:: dynamic:: filter_list::)
fi
ulimit -c 0
sandbox=(
    bwrap --unshare-net --unshare-pid --die-with-parent --ro-bind / /
    --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run --tmpfs /home
    --ro-bind "$bundle" "$bundle" --ro-bind "$testbin" /tmp/web
    --clearenv --setenv PATH /usr/bin:/bin --setenv LANG C.UTF-8
    --setenv HOME /tmp --setenv MELLOW_CEF_UBO "$helper" --chdir /tmp
)
"${sandbox[@]}" "${fixtures[@]}" /tmp/web --ignored --test-threads 2 "${suites[@]}"

# Only the private fixture can identify the background renderer for the
# failure test. Keep it out of the application bundle and its profile.
target="$PWD/target/cef-ubo-helper"
CEF_PATH="${CEF_PATH:-$PWD/target/cef/sdk}" CARGO_TARGET_DIR="$target" \
    cargo build --locked --release --manifest-path helpers/cef/Cargo.toml \
    --features experimental-ubo --example observe-blocker
exec "${sandbox[@]}" --ro-bind "$target/release/examples/observe-blocker" "$helper" \
    --setenv MELLOW_ISOLATED_CHECK 1 /tmp/web --ignored --test-threads 1 blocker_exit::
