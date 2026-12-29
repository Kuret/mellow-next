#!/usr/bin/env bash
# Drive the real Kotlin/JNA and Swift/C bindings on one host. No simulator required.
set -euo pipefail
cd "$(dirname "$0")/.."
scripts/test-swift.sh
android/gradlew -p android :app:testDebugUnitTest \
    --tests app.mellownext.lab.SessionTest --tests app.mellownext.lab.SpaceInteropTest \
    -PmellowSwiftPeer="$PWD/target/swift-smoke/smoke" \
    --rerun
