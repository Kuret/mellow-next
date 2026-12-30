#!/usr/bin/env bash
# Build the pinned upstream tree with one additional target. Only the
# compilation step can access the network. Test processes use loopback.
set -euo pipefail
cd "$(dirname "$0")/.."
repo=$PWD
umask 077
if [[ $(uname -sm) != 'Linux x86_64' ]]; then
    echo 'The Ladybird lab requires x86-64 Linux.' >&2
    exit 1
fi
jobs=${JOBS:-8}
[[ $jobs =~ ^[1-9][0-9]*$ ]]
for tool in bwrap cmake clang clang++ git ninja jq tar curl python3 zip nasm patchelf flock timeout; do
    command -v "$tool" >/dev/null || { echo "Missing tool: $tool" >&2; exit 1; }
done
case "$#:$*" in
    0:)
        linked=OFF
        pin=alpha
        ;;
    1:--previous)
        linked=ON
        pin=previous
        ;;
    1:--snapshot)
        linked=ON
        pin=snapshot
        ;;
    *)
        echo 'Usage: scripts/ladybird-lab.sh [--snapshot|--previous]' >&2
        exit 2
        ;;
esac
if [[ ${MELLOW_LADYBIRD_VALIDATE:-} == 1 && ( $linked != ON || -z ${MELLOW_TEST_RENDER_NODE:-} ) ]]; then
    echo 'Vulkan validation needs --snapshot or --previous with MELLOW_TEST_RENDER_NODE.' >&2
    exit 2
fi
pins=helpers/ladybird/pins.json
revision=$(jq -er ".$pin.revision" "$pins")
digest=$(jq -er ".$pin.sha256" "$pins")
root="$repo/target/ladybird/$revision"
mkdir -p "$root"
exec 9>"$root/.build.lock"
flock -n 9 || { echo 'A Ladybird build is already running.' >&2; exit 1; }
stage=$(mktemp -d "$root/.stage.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT

fetch() {
    local name=$1 digest=$2 url=$3
    if [[ ! -f $root/$name ]]; then
        if [[ -n ${MELLOW_DOWNLOAD_CACHE:-} && -f $MELLOW_DOWNLOAD_CACHE/$revision/$name ]]; then
            cp "$MELLOW_DOWNLOAD_CACHE/$revision/$name" "$stage/$name"
        elif [[ -n ${MELLOW_DOWNLOAD_CACHE:-} && -f $MELLOW_DOWNLOAD_CACHE/$name ]]; then
            cp "$MELLOW_DOWNLOAD_CACHE/$name" "$stage/$name"
        else
            curl --fail --show-error --location --retry 3 --proto '=https' --proto-redir '=https' \
                --output "$stage/$name" "$url"
        fi
        printf '%s  %s\n' "$digest" "$stage/$name" | sha256sum --check
        mv "$stage/$name" "$root/$name"
    fi
    printf '%s  %s\n' "$digest" "$root/$name" | sha256sum --check
}
fetch ladybird.tar.gz "$digest" \
    "https://codeload.github.com/LadybirdBrowser/ladybird/tar.gz/$revision"
fetch ublock.xpi "$(jq -er '.ublock.sha256' "$pins")" "$(jq -er '.ublock.url' "$pins")"

targets=(mellow-ladybird)
if [[ $linked == ON ]]; then
    fetch ublock-1.78.0.xpi "$(jq -er '.prior_ublock.sha256' "$pins")" "$(jq -er '.prior_ublock.url' "$pins")"
    targets+=(mellow-ladybird-prior)
fi

if [[ ! -d $root/src ]]; then
    mkdir "$stage/src"
    tar -xzf "$root/ladybird.tar.gz" --strip-components=1 --no-same-owner --no-same-permissions -C "$stage/src"
    mv "$stage/src" "$root/src"
fi
build="$root/src/Build/release"
# shellcheck source=scripts/tests/ladybird-skia.sh
source scripts/tests/ladybird-skia.sh
(
    cd "$root/src"
    export CC=clang CXX=clang++ GIT_CEILING_DIRECTORIES=$root GIT_TERMINAL_PROMPT=0
    # The Linux snapshot checks the original input in WebContent and can
    # hold an attachment response until its own view approves the transfer.
    if [[ $linked == ON ]]; then
        for patch in "$repo"/helpers/ladybird/{ime,file,download,edit}-target.patch; do
            if ! git apply --no-index --reverse --check "$patch" 2>/dev/null; then
                git apply --no-index "$patch"
            fi
            git apply --no-index --reverse --check "$patch"
        done
    fi
    export VCPKG_ROOT="$PWD/Build/vcpkg-release" VCPKG_DISABLE_METRICS=1
    export LADYBIRD_SOURCE_DIR="$PWD" LADYBIRD_MAIN_SOURCE_DIR="$PWD"
    export VCPKG_MAX_CONCURRENCY=$jobs CARGO_BUILD_JOBS=$jobs
    export PATH="$PATH:$VCPKG_ROOT"
    # A previous interrupted bootstrap can leave the right revision
    # checked out without the tool that builds its dependencies.
    python3 Meta/ladybird.py vcpkg -j "$jobs"
    [[ -x $VCPKG_ROOT/vcpkg ]] || "$VCPKG_ROOT/bootstrap-vcpkg.sh" -disableMetrics
    python3 Meta/ladybird.py deps --cc clang --cxx clang++ -j "$jobs"
    cmake --preset Release -S . -B "$build" \
        -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++ \
        -DVCPKG_MANIFEST_INSTALL=OFF -DVCPKG_TARGET_TRIPLET=x64-linux-dynamic -DVCPKG_HOST_TRIPLET=x64-linux-dynamic \
        -DBUILD_TESTING=OFF -DLADYBIRD_ENABLE_UPDATE_CHECK=OFF -DLADYBIRD_ENABLE_CCACHE=OFF \
        -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_FLAGS_RELEASE="-O2 -DNDEBUG" -DCMAKE_C_FLAGS_RELEASE="-O2 -DNDEBUG" \
        -DMELLOW_LADYBIRD_LINKED="$linked" \
        -DCMAKE_PROJECT_ladybird_INCLUDE="$repo/helpers/ladybird/project.cmake"
    cmake --build "$build" --target "${targets[@]}" -j "$jobs"
    if [[ $linked == ON && -n ${MELLOW_TEST_RENDER_NODE:-} ]]; then
        cd "$repo"
        build_ladybird_skia "$root" "$stage"
    fi
)
test -x "$build/bin/mellow-ladybird"
runtime=()
for sub in bin lib libexec share vcpkg_installed/x64-linux-dynamic/lib; do
    runtime+=(--ro-bind "$build/$sub" "$build/$sub")
done
run_checks() {
    local feature=$1 suite=$2 testbin
    local helper=mellow-ladybird xpi=ublock.xpi
    local validate=0
    local -a options=() overlay=() tests=(ladybird_ --skip ::ladybird_extension_upgrade --skip graphics::ladybird_animation)
    if [[ ${3:-} == frames || ${3:-} == textures ]]; then
        # The CPU and memory samples must only include this helper tree.
        tests=(--exact graphics::ladybird_animation)
        if [[ $3 == textures ]]; then
            options+=(--setenv MELLOW_LADYBIRD_TEXTURES 1)
        fi
        if [[ -n ${MELLOW_TEST_RENDER_NODE:-} ]]; then
            # shellcheck source=scripts/tests/render-node.sh
            source scripts/tests/render-node.sh
            bind_test_render_node options
            bind_ladybird_skia overlay "$root"
            if [[ ${MELLOW_LADYBIRD_VALIDATE:-} == 1 ]]; then
                validate=1
                options+=(--setenv MELLOW_LADYBIRD_VALIDATE 1)
            fi
            local match=${MELLOW_RENDERER_MATCH:?Set MELLOW_RENDERER_MATCH to part of the GPU name.}
            options+=(--setenv MELLOW_RENDERER_MATCH "$match")
        fi
    elif [[ -n ${3:-} ]]; then
        # The registry associates an add-on ID with its first path. Mount
        # just one verified XPI at that path in each private namespace.
        options+=(--bind "$stage/upgrade" /tmp/extension-upgrade --setenv MELLOW_EXTENSION_UPGRADE "$3")
        tests=(--exact ladybird_profiles::ladybird_extension_upgrade)
        if [[ $3 == prior ]]; then
            helper=mellow-ladybird-prior
            xpi=ublock-1.78.0.xpi
        fi
    fi
    test -x "$build/bin/$helper"
    ulimit -c 0
    cargo test --locked -p mellow-host --features "$feature" --test "$suite" --no-run --message-format=json >"$stage/build.json"
    testbin=$(jq -r --arg suite "$suite" 'select(.target.name==$suite and .executable)|.executable' "$stage/build.json")
    test -x "$testbin"
    timeout -k 2s 120s bwrap --die-with-parent --new-session --unshare-all --clearenv \
        --setenv PATH /usr/bin --setenv LANG C.UTF-8 --setenv HOME /tmp --setenv XDG_RUNTIME_DIR /tmp --setenv TMPDIR /tmp \
        --setenv MELLOW_LADYBIRD "$build/bin/$helper" \
        --ro-bind /usr /usr --ro-bind /bin /bin --ro-bind /lib /lib --ro-bind-try /lib64 /lib64 \
        --ro-bind "$repo/helpers/ladybird/fonts.conf" /etc/fonts/fonts.conf --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache \
        --ro-bind /etc/hosts /etc/hosts --ro-bind-try /etc/nsswitch.conf /etc/nsswitch.conf \
        --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /dev/shm \
        --ro-bind "$testbin" /test --ro-bind "$root/$xpi" /mellow-fixture/ublock.xpi \
        "${options[@]}" "${runtime[@]}" "${overlay[@]}" --chdir /tmp -- /test --nocapture --ignored --test-threads=1 "${tests[@]}" 2>&1 | tee "$stage/runtime.log"
    if [[ $validate == 1 ]]; then
        grep -Fq 'Inserted device layer "VK_LAYER_KHRONOS_validation"' "$stage/runtime.log" || {
            echo 'The Vulkan loader did not activate the validation layer in the Ladybird helper.' >&2
            exit 1
        }
        if grep -Eq 'Validation Error|VUID-|ERROR / SPEC' "$stage/runtime.log"; then
            echo 'Vulkan validation failed in the Ladybird test.' >&2
            exit 1
        fi
    fi
    if grep -q 'self.wrappedJSObject' "$stage/runtime.log"; then
        echo 'Ladybird reported an extension compatibility error despite the filter results.' >&2
        [[ $linked == OFF ]] || exit 1
    fi
}
run_checks ladybird-tests engines
if [[ $linked == ON ]]; then
    run_checks ladybird-comparison web
    run_checks ladybird-profiles web
    run_checks ladybird-profiles web frames
    grep -Fq 'CPU ms/frame' "$stage/runtime.log"
    # Without a render node the same request must fall back to bitmaps.
    run_checks ladybird-profiles web textures
    mkdir "$stage/upgrade"
    run_checks ladybird-profiles web prior
    grep -Fq 'uBlock0@raymondhill.net 1.78.0 (MV2)' "$stage/runtime.log"
    run_checks ladybird-profiles web current
    grep -Fq 'uBlock0@raymondhill.net 1.78.2 (MV2)' "$stage/runtime.log"
fi
