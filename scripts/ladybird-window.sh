#!/usr/bin/env bash
# Use the packaged engines, a dedicated shell build and synthetic data.
# The shared script's network server, two clients, compositor and relay run
# entirely inside one new namespace. The host desktop stays inaccessible.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
ulimit -c 0
pins=helpers/ladybird/pins.json
root="$PWD/target/ladybird/$(jq -er '.snapshot.revision' "$pins")"
build="$root/src/Build/release"
bin=${MELLOW_BIN:?Set MELLOW_BIN to the extracted Linux Mellow-Next directory.}
for file in "$bin/mellow-lab" "$bin/cef/mellowcef" "$bin/gecko/firefox" "$bin/webkit/mellow-webkit" "$build/bin/mellow-ladybird"; do
    if [[ ! -x $file ]]; then
        printf 'Missing test component: %s\n' "$file" >&2
        exit 1
    fi
done
printf '%s  %s\n' "$(jq -er '.ublock.sha256' "$pins")" "$root/ublock.xpi" | sha256sum --check
cargo build --locked -p mellow-wayland --example smoke-pointer
# Do not leave an experimental executable in the usual packaging directory.
cargo build --locked --release -p mellow-desktop --features ladybird-lab --target-dir target/ladybird/desktop
desktop="$PWD/target/ladybird/desktop/release/mellow-desktop"
runtime=()
if [[ ${MELLOW_TEST_HYPRLAND:-} == 1 ]]; then
    # shellcheck source=scripts/tests/hyprland.sh
    source scripts/tests/hyprland.sh
    bind_test_hyprland runtime
fi
runner=scripts/browser-smoke.py
test_mode=(--four-engines)
if [[ ${1:-} == --graphics && $# == 1 ]]; then
    # Sway can change output scale without restarting the test window.
    [[ ${MELLOW_TEST_HYPRLAND:-} != 1 ]]
    # shellcheck source=scripts/tests/render-node.sh
    source scripts/tests/render-node.sh
    bind_test_render_node runtime
    match=${MELLOW_RENDERER_MATCH:?Set MELLOW_RENDERER_MATCH to part of the GPU name.}
    runtime+=(--setenv MELLOW_RENDERER_MATCH "$match")
    runner=scripts/graphics-smoke.py
    test_mode=(--ladybird --validate --timings)
    if [[ -n ${MELLOW_TEST_WINDOW_ICD:-} ]]; then
        test_mode+=(--window-icd "$MELLOW_TEST_WINDOW_ICD" --expect-readback)
    fi
elif [[ ${1:-} == --sites && $# == 1 ]]; then
    test_mode=(--ladybird --device-sites)
    certs=$(mktemp -d)
    trap 'rm -rf -- "$certs"' EXIT
    scripts/tests/site-certificate.sh "$certs"
    runtime+=(--ro-bind "$certs/root.crt" /etc/ssl/certs/ca-certificates.crt)
    runtime+=(--ro-bind "$certs" /mellow-tls --setenv MELLOW_FIXTURE_TLS /mellow-tls)
    # Give the test bus its own identity without mounting /etc/passwd
    # or the host's machine ID. The test unlocks a disposable keyring.
    if [[ ${MELLOW_TEST_HYPRLAND:-} != 1 ]]; then
        exec 3<<<"lab:x:$(id -u):$(id -g):Lab:/tmp:/bin/sh"
        exec 4<<<"$(tr -d '-' </proc/sys/kernel/random/uuid)"
        runtime+=(--ro-bind-data 3 /etc/passwd --ro-bind-data 4 /etc/machine-id)
    fi
elif [[ ${1:-} == --fullscreen && $# == 1 ]]; then
    test_mode=(--ladybird --fullscreen)
elif [[ ${1:-} == --preedit && $# == 1 ]]; then
    cargo build --locked -p mellow-wayland --example smoke-ime
    test_mode=(--ladybird --preedit)
    runtime+=(--ro-bind "$PWD/target/debug/examples/smoke-ime" /work/target/debug/examples/smoke-ime)
elif [[ $# != 0 ]]; then
    exit 2
fi
for sub in bin lib libexec share vcpkg_installed/x64-linux-dynamic/lib; do
    runtime+=(--ro-bind "$build/$sub" "$build/$sub")
done
if [[ ${1:-} == --graphics ]]; then
    # shellcheck source=scripts/tests/ladybird-skia.sh
    source scripts/tests/ladybird-skia.sh
    bind_ladybird_skia runtime "$root"
fi
timeout -k 3s 100s bwrap --die-with-parent --new-session --unshare-all --clearenv \
    --setenv PATH /usr/bin:/bin --setenv LANG C.UTF-8 --setenv HOME /tmp --setenv TMPDIR /tmp \
    --setenv XDG_RUNTIME_DIR /tmp --setenv PYTHONDONTWRITEBYTECODE 1 --setenv PYTHONUNBUFFERED 1 \
    --setenv MELLOW_LADYBIRD "$build/bin/mellow-ladybird" \
    --setenv MELLOW_BIN /app --setenv MELLOW_CEF_OSR /app/cef/mellowcef \
    --setenv MELLOW_WEBKIT /app/webkit/mellow-webkit \
    --ro-bind /usr /usr --ro-bind /bin /bin --ro-bind /lib /lib --ro-bind-try /lib64 /lib64 \
    --ro-bind /etc/fonts /etc/fonts --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache \
    --ro-bind /etc/hosts /etc/hosts --ro-bind-try /etc/nsswitch.conf /etc/nsswitch.conf \
    --dir /sys/block --dir /sys/bus --dir /sys/class --dir /sys/dev --dir /sys/devices \
    --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /dev/shm \
    --ro-bind "$bin/cef" /app/cef --ro-bind "$bin/gecko" /app/gecko --ro-bind "$bin/webkit" /app/webkit \
    --ro-bind "$root/ublock.xpi" /mellow-fixture/ublock.xpi \
    --ro-bind "$desktop" /app/mellow-desktop --ro-bind "$bin/mellow-lab" /app/mellow-lab \
    --ro-bind "$PWD/scripts" /work/scripts --ro-bind "$PWD/crates/host/tests/web" /work/crates/host/tests/web \
    --ro-bind "$PWD/crates/lab/src/trial" /work/crates/lab/src/trial --ro-bind "$PWD/artwork" /work/artwork \
    --ro-bind "$PWD/target/debug/examples/smoke-pointer" /work/target/debug/examples/smoke-pointer \
    "${runtime[@]}" --chdir /work -- python3 "$runner" "${test_mode[@]}"
