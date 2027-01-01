#!/usr/bin/env bash
# Check the uBlock Origin helper on a Mac. desktop-lab.sh builds it first:
#
#   MELLOW_MACOS_UBO_WORK="$PWD/target/cef-ubo" \
#       scripts/desktop-lab.sh helpers/cef/experimental/check-macos.sh
#
# With MELLOW_MACOS_UBO_FIXTURE=1 instead, the helper runs on stock CEF, which
# has to stop every page before it reaches the network. Every page here is
# local and every profile is temporary. Chromium gets a mock keychain.
set -euo pipefail

cd "$(dirname "$0")/../../.."
[[ $(uname -s) == Darwin ]] || { echo "Run this on a Mac." >&2; exit 1; }
# The second run of this script, below, also has the stock helper.
export MELLOW_CEF_UBO="${MELLOW_CHECK_UBO:-${MELLOW_CEF_UBO:-}}"
if [[ ! -x $MELLOW_CEF_UBO ]]; then
    echo "Start this through scripts/desktop-lab.sh with MELLOW_MACOS_UBO_WORK or MELLOW_MACOS_UBO_FIXTURE set." >&2
    exit 1
fi

# Cargo also succeeds when a name matches no test at all.
host_tests() {
    local suite=$1 expected=$2 log
    shift 2
    log=$(mktemp)
    cargo test --locked -p mellow-host --test "$suite" --features extension-tests -- \
        --ignored "$@" 2>&1 | tee "$log"
    if ! grep -Eq "^test result: ok\. $expected passed" "$log"; then
        rm -f "$log"
        echo "Expected $expected tests to run." >&2
        return 1
    fi
    rm -f "$log"
}

if [[ -z ${MELLOW_CHECK_UBO:-} ]]; then
    echo "Checking the parts of the helper on their own."
    (
        export CARGO_TARGET_DIR="$PWD/target/cef"
        export CEF_PATH="${CEF_PATH:-$CARGO_TARGET_DIR/sdk}"
        cargo test --locked --release --features experimental-ubo \
            --manifest-path helpers/cef/Cargo.toml --bins
    )
fi

if [[ ${MELLOW_MACOS_UBO_FIXTURE:-0} == 1 ]]; then
    echo "Checking that the helper refuses stock Chromium."
    host_tests web 3 --exact --test-threads 1 \
        chromium_stock::unavailable_extension_stops_both_launch_paths \
        chromium_ubo::modified_extension_cannot_load_a_tab \
        chromium_ubo::a_helper_of_its_own_refuses_the_profile_that_tabs_use
    exit
fi

if [[ -z ${MELLOW_CHECK_UBO:-} ]]; then
    # One test moves a profile from stock Chromium to this runtime. Build the
    # stock helper too, and come back with both.
    echo "Building the stock helper for the profile check."
    env -u MELLOW_MACOS_UBO_WORK MELLOW_CHECK_UBO="$MELLOW_CEF_UBO" \
        scripts/desktop-lab.sh helpers/cef/experimental/check-macos.sh
    exit
fi

[[ -x ${MELLOW_CEF_OSR:-} ]] || { echo "The stock helper is missing." >&2; exit 1; }
# The helper refuses a path with links, such as /var on a Mac.
copy=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$copy"' EXIT
# A second location simulates the next release in a new directory.
ditto "${MELLOW_CEF_UBO%/Contents/MacOS/mellowcef}" "$copy/mellowcef.app"
export MELLOW_CEF_REPLACEMENT="$copy/mellowcef.app/Contents/MacOS/mellowcef"

echo "Checking that uBlock Origin stops its tabs when it goes away."
host_tests web 1 --exact blocker_process::every_tab_stops
echo "Checking pages, profiles and the uBlock Origin dashboard."
host_tests web '[1-9][0-9]*' --test-threads 2 chromium_ubo:: \
    partitions::browser_ uploads::browser_ downloads::browser_
echo "Checking that pages follow light and dark mode."
host_tests color_scheme 3 --test-threads 1 chromium_ubo
if [[ -n ${MELLOW_GECKO:-} ]]; then
    echo "Comparing with Gecko."
    host_tests web '[1-9][0-9]*' --test-threads 2 comparison:: consent:: dynamic:: filter_list::
fi
echo "All checks of Chromium with uBlock Origin passed."
