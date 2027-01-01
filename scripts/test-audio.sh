#!/usr/bin/env bash
# Exercise real decoders and audio output, without any real speakers or microphones.
set -euo pipefail
cd "$(dirname "$0")/.."
bin=$(realpath "$1")
shift
mounts=(--ro-bind "$bin" /kit)
if [[ ${1:-} == --windows ]]; then
    test -f "$bin"
    mounts+=(--ro-bind "$PWD/scripts" /project/scripts)
    if [[ -n ${MELLOW_TEST_X11:-} ]]; then
        mounts+=(--ro-bind "$MELLOW_TEST_X11" /x11)
    fi
else
    features=audio-tests
    if [[ ${1:-} == --ladybird || ( ${1:-} == --window && ${2:-} == ladybird ) ]]; then
        test -x "$bin/bin/mellow-ladybird"
        features+=,ladybird-profiles
        mounts=(--setenv MELLOW_LADYBIRD "$bin/bin/mellow-ladybird"
            --ro-bind "$bin/../../../ublock.xpi" /mellow-fixture/ublock.xpi
            --ro-bind "$PWD/helpers/ladybird/fonts.conf" /etc/fonts/fonts.conf)
        # Run against the local build tree, without mounting the sources,
        # developer home or the rest of the checkout.
        for sub in bin lib libexec share vcpkg_installed/x64-linux-dynamic/lib; do
            mounts+=(--ro-bind "$bin/$sub" "$bin/$sub")
        done
        if [[ ${1:-} == --window ]]; then
            cargo build --locked --release -p mellow-desktop -p mellow-lab \
                --features mellow-desktop/ladybird-audio-test --target-dir target/ladybird/desktop
            for app in mellow-desktop mellow-lab; do
                mounts+=(--ro-bind "$PWD/target/ladybird/desktop/release/$app" "/kit/$app")
            done
        fi
    else
        test -x "$bin/cef-ubo/mellowcef" || test -x "$bin/cef/mellowcef"
        test -x "$bin/gecko/firefox"
        test -x "$bin/webkit/mellow-webkit"
    fi
    if [[ ${1:-} == --window ]]; then
        cargo build --locked -p mellow-wayland --example smoke-pointer
        mounts+=(--ro-bind "$PWD/scripts" /project/scripts
            --ro-bind "$PWD/target/debug/examples/smoke-pointer" /project/target/debug/examples/smoke-pointer)
    else
        runner=$(cargo test --locked -p mellow-host --test web --features "$features" \
            --no-run --message-format=json | python3 -c '
import json,sys
print(next(obj["executable"] for obj in map(json.loads,sys.stdin)
    if obj.get("executable") and obj["target"]["name"] == "web"))
')
        mounts+=(--ro-bind "$runner" /test)
    fi
fi
if [[ -n ${MELLOW_TEST_SWRAST:-} ]]; then
    mounts+=(--ro-bind "$MELLOW_TEST_SWRAST" /display)
fi
if [[ ${1:-} == --windows || ${1:-} == --window ]]; then
    for name in field.html field.js; do
        mounts+=(--ro-bind "$PWD/crates/lab/src/trial/$name" "/project/field/$name")
    done
fi
libs=()
if [[ ${1:-} != --windows && -n ${MELLOW_TEST_WEBKIT_LIBDIR:-} ]]; then
    libs=(--overlay-src /usr/lib --overlay-src "$MELLOW_TEST_WEBKIT_LIBDIR" --ro-overlay /usr/lib)
fi
bwrap --clearenv --unshare-net --unshare-pid --die-with-parent --unshare-ipc --new-session \
    --ro-bind /usr /usr "${libs[@]}" --ro-bind /sys /sys --ro-bind /etc /etc \
    --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run --perms 0700 --dir /run/sound \
    --ro-bind /bin /bin --ro-bind /lib /lib --ro-bind-try /lib64 /lib64 \
    "${mounts[@]}" --chdir /tmp \
    --setenv XDG_RUNTIME_DIR /run/sound --setenv HOME /tmp/home --setenv PATH /usr/bin \
    --setenv LANG C.UTF-8 dbus-run-session -- bash -s -- "$@" <<'RUN'
set -eu
umask 077
# The PulseAudio client and server can race to create this directory.
mkdir -p "$HOME" "$XDG_RUNTIME_DIR/pulse"
pipewire 2>pw.log &
server=$!
wireplumber 2>wire.log &
manager=$!
pipewire-pulse 2>pulse.log &
pulse=$!
trap 'kill "$pulse" "$manager" "$server" 2>/dev/null || true' EXIT
for i in {1..100}; do
    if [[ -S "$XDG_RUNTIME_DIR/pulse/native" ]] && pactl info >/dev/null 2>&1; then break; fi
    sleep .05
done
pactl info >info || { cat pw.log wire.log pulse.log;exit 1; }
pactl load-module module-null-sink sink_name=check rate=48000 channels=2
# Wait for the session manager to adopt the sink.
for i in {1..100}; do
    if pactl set-default-sink check 2>/dev/null && [[ $(pactl get-default-sink) == check ]]; then
        break
    fi
    sleep .05
done
[[ $(pactl get-default-sink) == check ]] || { cat wire.log; exit 1; }
for n in a b; do
    hz=750
    if [[ $n == b ]]; then hz=1250; fi
    ffmpeg -v error -nostdin -f lavfi -i "color=c=gray:s=64x48:r=12:d=12" \
        -f lavfi -i "sine=frequency=$hz:duration=12:sample_rate=48000" \
        -c:v libvpx -threads 1 -c:a libopus "tone-$n.webm"
done
pactl list sources short
export MELLOW_NULL_SINK=check
if [[ ${1:-} == --ladybird ]]; then
    /test --ignored --nocapture --exact sound::ladybird
    exit
fi
args=()
if [[ -x /kit/cef-ubo/mellowcef ]]; then
    export MELLOW_CEF_UBO=/kit/cef-ubo/mellowcef
    args+=(--skip sound::chromium_stock)
else
    export MELLOW_CEF_OSR=/kit/cef/mellowcef
    args+=(--skip sound::chromium_with_ublock)
fi
export MELLOW_GECKO=/kit/gecko/firefox MELLOW_WEBKIT=/kit/webkit/mellow-webkit
if [[ ${1:-} == --window || ${1:-} == --windows ]]; then
    if [[ -d /display ]]; then
        export PATH="/display/bin:$PATH" LD_LIBRARY_PATH=/display/lib
        export VK_DRIVER_FILES=/display/share/vulkan/icd.d/lvp_icd.json
    fi
    if [[ $1 == --windows ]]; then
        if [[ -d /x11 ]]; then
            export PATH="/x11/bin:$PATH" LD_LIBRARY_PATH="/x11/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
            export XDG_DATA_DIRS=/x11/share:/usr/share
        fi
        # The private namespace has no DRM devices. Avoid loading GPU drivers
        # that require device discovery to work during Xvfb startup.
        mesa=/usr/share/glvnd/egl_vendor.d/50_mesa.json
        if [[ -f $mesa ]]; then export __EGL_VENDOR_LIBRARY_FILENAMES=$mesa; fi
        export PULSE_SERVER=unix:/run/sound/pulse/native
        python3 -Bu /project/scripts/windows-ui.py /kit --sound "${2:-Chromium}"
        exit
    fi
    export MELLOW_BIN=/kit
    python3 -Bu /project/scripts/audio-window.py "${2:-chromium}"
    exit
fi
/test --ignored --nocapture --test-threads 1 "${args[@]}" "sound::${1:-}"
RUN
