#!/usr/bin/env bash
# Build the browser and Mellow Checks. Run the tests on one iPhone Simulator.
# Keep this compatible with the system's Bash 3.2.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
# ios-core.sh expects Cargo's usual output paths.
unset CARGO_TARGET_DIR CARGO_BUILD_TARGET
export CARGO_INCREMENTAL=0

out="$PWD/target/ios-simulator"

fail() {
  echo "$*" >&2
  exit 1
}

prepare() {
  local channel free
  for tool in rustup python3 git; do
    command -v "$tool" >/dev/null || fail "Install $tool first."
  done
  xcodebuild -version
  python3 -c 'import sys; sys.exit(tuple(map(int, sys.argv[1].split(".")[:2])) < (18, 4))' "$sdk" ||
    fail "Select Xcode with the iOS 18.4 SDK or newer. Found $sdk."
  free=$(df -Pk . | awk 'NR == 2 { print int($4 / 1048576) }')
  echo "iOS SDK $sdk, $free GiB free"
  [[ $free -ge ${MELLOW_MIN_FREE_GB:-8} ]] || fail "Need at least ${MELLOW_MIN_FREE_GB:-8} GiB free."
  channel=$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)
  [[ -n $channel ]] || fail "No channel in rust-toolchain.toml."
  rustup toolchain install "$channel" --profile minimal --component rustfmt \
    --component clippy --target "$triple" --no-self-update
}

# Print the ID and name of one iPhone Simulator. Use the newest runtime that
# the selected SDK supports. Never create a device or download a runtime.
pick() {
  xcrun simctl list devices available --json | python3 -c '
import json, re, sys
sdk = tuple(map(int, sys.argv[1].split(".")[:2]))
wanted = sys.argv[2]
found = []
for runtime, devices in json.load(sys.stdin)["devices"].items():
    match = re.search(r"\.iOS-(\d+)-(\d+)", runtime)
    if not match:
        continue
    version = tuple(map(int, match.groups()))
    if not (17, 0) <= version <= sdk:
        continue
    for device in devices:
        if not device.get("isAvailable") or not device["name"].startswith("iPhone"):
            continue
        if wanted and device["udid"] != wanted:
            continue
        found.append(((-version[0], -version[1]), device["name"], device["udid"]))
if not found:
    sys.exit("No matching iPhone simulator is installed for iOS SDK " + sys.argv[1] + ".")
_, name, udid = min(found)
print(udid, name)
' "$sdk" "${MELLOW_SIMULATOR_ID:-}"
}

# Leave ad hoc signing on. Xcode then embeds the simulator entitlements that
# the Keychain needs. It uses no team, certificate or profile.
xcode() {
  local scheme=MellowSiteChecks configuration=SiteCheck
  if [[ $1 == build ]]; then
    scheme=MellowNext
    configuration=Debug
  fi
  xcodebuild "$@" \
    -project ios/MellowNext.xcodeproj -scheme "$scheme" -configuration "$configuration" \
    -destination "platform=iOS Simulator,id=$udid" -destination-timeout 120 \
    -derivedDataPath "$out/DerivedData" \
    ARCHS="$arch" ONLY_ACTIVE_ARCH=YES
}

build_apps() {
  # The regular launch path is compiled out of the checks bundle.
  xcode build
  xcode build-for-testing
}

run_tests() {
  # Let xcodebuild manage the Simulator for its test run.
  local results
  results=$(mktemp -d "$out/run.XXXXXXXX")
  # SiteChecks alone may wait 27 minutes for its three reports.
  xcode test-without-building "$@" -resultBundlePath "$results/Tests.xcresult" \
    -parallel-testing-enabled NO -test-timeouts-enabled YES \
    -default-test-execution-time-allowance 1800 -maximum-test-execution-time-allowance 1800
}

action=${1:-all}
case "$action" in
  prepare | build | test | repeat-sites | all) ;;
  *) fail "Usage: $0 [prepare|build|test|repeat-sites|all]" ;;
esac
[[ $(uname -s) == Darwin ]] || fail "Run this script on a Mac."
arch=$(uname -m)
case "$arch" in
  arm64) triple=aarch64-apple-ios-sim ;;
  x86_64) triple=x86_64-apple-ios ;;
  *) fail "Unsupported Mac processor $arch" ;;
esac
sdk=$(xcrun --sdk iphonesimulator --show-sdk-version)
# A substitution inside read would hide a failed lookup.
device=$(pick)
read -r udid name <<<"$device"
echo "Simulator $name ($udid)"
mkdir -p "$out"

case "$action" in
  prepare) prepare ;;
  build) build_apps ;;
  test) run_tests ;;
  repeat-sites)
    run_tests -only-testing:MellowSimulatorTests/SiteChecks \
      -run-tests-until-failure -test-iterations 5
    ;;
  all)
    prepare
    build_apps
    run_tests
    ;;
esac
