#!/usr/bin/env bash
# Run only disposable profiles. Keep every page inside this network namespace.
set -euo pipefail

cd "$(dirname "$0")/../../.."
helper=$(realpath -e "${MELLOW_CEF_UBO:-target/cef-ubo/bundle/mellowcef}")
test -x "$helper"
bundle=$(dirname "$helper")
test -f "$bundle/mellow-ublock/manifest.json"
testbin=$(
    cargo test -p mellow-host --locked --test web --features extension-tests \
        --no-run --message-format=json \
        | jq -er 'select(.target.name=="web" and .executable!=null)|.executable'
)
test -x "$testbin"
fixtures=()
suites=(chromium_ubo)
if [[ -n ${MELLOW_GECKO:-} ]]; then
    gecko=$(realpath -e "$MELLOW_GECKO")
    test -x "$gecko"
    runtime=$(dirname "$gecko")
    fixtures+=(--ro-bind "$runtime" "$runtime" --setenv MELLOW_GECKO "$gecko")
    suites+=(comparison:: dynamic::)
fi
ulimit -c 0
exec bwrap --unshare-net --unshare-pid --die-with-parent --ro-bind / / \
    --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run --tmpfs /home \
    --ro-bind "$bundle" "$bundle" --ro-bind "$testbin" /tmp/web \
    --clearenv --setenv PATH /usr/bin:/bin --setenv LANG C.UTF-8 \
    --setenv HOME /tmp --setenv MELLOW_CEF_UBO "$helper" --chdir /tmp \
    "${fixtures[@]}" /tmp/web --ignored --test-threads 2 "${suites[@]}"
