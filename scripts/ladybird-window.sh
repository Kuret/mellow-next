#!/usr/bin/env bash
# Use the packaged engines, a dedicated shell build and synthetic data.
# The shared script's network server, two clients, Sway and relay run
# entirely inside one new namespace. The host desktop stays inaccessible.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
ulimit -c 0
root="$PWD/target/ladybird/2be9ce865c9f1355aa58823c8edc3bc177519b55"
build="$root/src/Build/release"
bin=${MELLOW_BIN:?Set MELLOW_BIN to the extracted Linux Mellow-Next directory.}
for file in "$bin/mellow-lab" "$bin/cef/mellowcef" "$bin/gecko/firefox" "$bin/webkit/mellow-webkit" "$build/bin/mellow-ladybird"; do
    if [[ ! -x $file ]]; then
        printf 'Missing test component: %s\n' "$file" >&2
        exit 1
    fi
done
printf '%s  %s\n' 8e2ab7a53250b3543318fe5bf98c5017333296b5d24d6070add67142818d10fe "$root/ublock.xpi" | sha256sum --check
cargo build --locked -p mellow-wayland --example smoke-pointer
# Do not leave an experimental executable in the usual packaging directory.
cargo build --locked --release -p mellow-desktop --features ladybird-lab --target-dir target/ladybird/desktop
desktop="$PWD/target/ladybird/desktop/release/mellow-desktop"
runtime=()
for sub in bin lib libexec share vcpkg_installed/x64-linux-dynamic/lib; do
    runtime+=(--ro-bind "$build/$sub" "$build/$sub")
done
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
    --ro-bind "$PWD/target/debug/examples/smoke-pointer" /work/target/debug/examples/smoke-pointer \
    "${runtime[@]}" --chdir /work -- python3 scripts/browser-smoke.py --four-engines
