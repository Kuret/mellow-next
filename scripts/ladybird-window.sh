#!/usr/bin/env bash
# Automated trials use two clients, a relay and synthetic data. --site
# instead drives one disposable client on its own private Sway display.
set -euo pipefail
launch=$PWD
cd "$(dirname "$0")/.."
sample=false
if [[ ${1:-} == --site ]]; then
    sample=true
    if [[ ${2:-} == --help ]]; then
        exec python3 -I scripts/ladybird_site.py --help
    fi
fi
umask 077
ulimit -c 0
pins=helpers/ladybird/pins.json
root="$PWD/target/ladybird/$(jq -er '.snapshot.revision' "$pins")"
build="$root/src/Build/release"
bin=${MELLOW_BIN:?Set MELLOW_BIN to the extracted Linux Mellow-Next directory.}
[[ $bin == /* ]] || bin=$launch/$bin
required=("$build/bin/mellow-ladybird")
if ! $sample; then
    required+=("$bin/mellow-lab" "$bin/cef/mellowcef" "$bin/gecko/firefox" "$bin/webkit/mellow-webkit")
fi
for file in "${required[@]}"; do
    if [[ ! -x $file ]]; then
        printf 'Missing test component: %s\n' "$file" >&2
        exit 1
    fi
done
printf '%s  %s\n' "$(jq -er '.ublock.sha256' "$pins")" "$root/ublock.xpi" | sha256sum --check
if ! $sample; then
    cargo build --locked -p mellow-wayland --example smoke-pointer
fi
# Do not leave an experimental executable in the usual packaging directory.
cargo build --locked --release -p mellow-desktop --features ladybird-lab --target-dir target/ladybird/desktop
desktop="$PWD/target/ladybird/desktop/release/mellow-desktop"
runtime=()
if $sample; then
    if [[ -n ${MELLOW_TEST_WEBKIT_LIBDIR:-} ]]; then
        runtime+=(--overlay-src /usr/lib --overlay-src "$MELLOW_TEST_WEBKIT_LIBDIR" --ro-overlay /usr/lib)
    fi
    if [[ -n ${MELLOW_TEST_SWRAST:-} ]]; then
        runtime+=(--ro-bind "$MELLOW_TEST_SWRAST/lib/libvulkan_lvp.so" /graphics/libvulkan_lvp.so
            --ro-bind "$MELLOW_TEST_SWRAST/share/vulkan/icd.d/lvp_icd.json" /graphics/lvp_icd.json
            --setenv LD_LIBRARY_PATH /graphics --setenv VK_DRIVER_FILES /graphics/lvp_icd.json)
    fi
elif [[ ${MELLOW_TEST_HYPRLAND:-} == 1 ]]; then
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
elif ! $sample && [[ $# != 0 ]]; then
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
sandbox=(bwrap --die-with-parent --new-session --unshare-all --clearenv \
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
    --ro-bind-try "$bin/cef" /app/cef --ro-bind-try "$bin/gecko" /app/gecko --ro-bind-try "$bin/webkit" /app/webkit \
    --ro-bind "$root/ublock.xpi" /mellow-fixture/ublock.xpi \
    --ro-bind "$desktop" /app/mellow-desktop "${runtime[@]}")
if $sample; then
    script=$PWD/scripts/ladybird_site.py
    cd "$launch"
    exec python3 -I "$script" "$@" -- "${sandbox[@]}"
fi
timeout -k 3s 100s "${sandbox[@]}" --ro-bind "$bin/mellow-lab" /app/mellow-lab \
    --ro-bind "$PWD/scripts" /work/scripts --ro-bind "$PWD/crates/host/tests/web" /work/crates/host/tests/web \
    --ro-bind "$PWD/crates/lab/src/trial" /work/crates/lab/src/trial --ro-bind "$PWD/artwork" /work/artwork \
    --ro-bind "$PWD/target/debug/examples/smoke-pointer" /work/target/debug/examples/smoke-pointer \
    --chdir /work -- python3 "$runner" "${test_mode[@]}"
