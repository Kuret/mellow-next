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
        revision=20fa4e74ebbca7b0db7c9ecd9ccc37f28756c649
        digest=bba7488378bbe55eee407add5de47d7d3901cc4ed72ceee2f67b32456515d31c
        ;;
    1:--snapshot)
        linked=ON
        revision=2be9ce865c9f1355aa58823c8edc3bc177519b55
        digest=effa260e569ceae35d195eda898acb065c06dee7c9e77438dd69dd95b6bc67d7
        ;;
    *)
        echo 'Usage: scripts/ladybird-lab.sh [--snapshot]' >&2
        exit 2
        ;;
esac
root="$repo/target/ladybird/$revision"
mkdir -p "$root"
exec 9>"$root/.build.lock"
flock -n 9 || { echo 'A Ladybird build is already running.' >&2; exit 1; }
stage=$(mktemp -d "$root/.stage.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT

fetch() {
    local name=$1 digest=$2 url=$3
    if [[ ! -f $root/$name ]]; then
        if [[ -n ${MELLOW_DOWNLOAD_CACHE:-} && -f $MELLOW_DOWNLOAD_CACHE/$name ]]; then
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
fetch ublock.xpi 8e2ab7a53250b3543318fe5bf98c5017333296b5d24d6070add67142818d10fe \
    'https://addons.mozilla.org/firefox/downloads/file/5456990/ublock_origin-1.78.2.xpi'

if [[ ! -d $root/src ]]; then
    mkdir "$stage/src"
    tar -xzf "$root/ladybird.tar.gz" --strip-components=1 --no-same-owner --no-same-permissions -C "$stage/src"
    mv "$stage/src" "$root/src"
fi
build="$root/src/Build/release"
(
    cd "$root/src"
    export CC=clang CXX=clang++ GIT_CEILING_DIRECTORIES=$root GIT_TERMINAL_PROMPT=0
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
    cmake --build "$build" --target mellow-ladybird -j "$jobs"
)
test -x "$build/bin/mellow-ladybird"
runtime=()
for sub in bin lib libexec share vcpkg_installed/x64-linux-dynamic/lib; do
    runtime+=(--ro-bind "$build/$sub" "$build/$sub")
done
# Use a minimal font configuration for the copy of Fontconfig supplied by vcpkg.
printf '%s\n' '<fontconfig><dir>/usr/share/fonts</dir><cachedir>/tmp/fonts</cachedir></fontconfig>' >"$stage/fonts.conf"
run_checks() {
    local feature=$1 suite=$2 testbin
    ulimit -c 0
    cargo test --locked -p mellow-host --features "$feature" --test "$suite" --no-run --message-format=json >"$stage/build.json"
    testbin=$(jq -r --arg suite "$suite" 'select(.target.name==$suite and .executable)|.executable' "$stage/build.json")
    test -x "$testbin"
    timeout -k 2s 120s bwrap --die-with-parent --new-session --unshare-all --clearenv \
        --setenv PATH /usr/bin --setenv LANG C.UTF-8 --setenv HOME /tmp --setenv XDG_RUNTIME_DIR /tmp --setenv TMPDIR /tmp \
        --setenv MELLOW_LADYBIRD "$build/bin/mellow-ladybird" \
        --ro-bind /usr /usr --ro-bind /bin /bin --ro-bind /lib /lib --ro-bind-try /lib64 /lib64 \
        --ro-bind "$stage/fonts.conf" /etc/fonts/fonts.conf --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache \
        --ro-bind /etc/hosts /etc/hosts --ro-bind-try /etc/nsswitch.conf /etc/nsswitch.conf \
        --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /dev/shm \
        --ro-bind "$testbin" /test --ro-bind "$root/ublock.xpi" /mellow-fixture/ublock.xpi \
        "${runtime[@]}" --chdir /tmp -- /test --nocapture --ignored --test-threads=1 ladybird_ 2>&1 | tee "$stage/runtime.log"
    if grep -q 'self.wrappedJSObject' "$stage/runtime.log"; then
        echo 'Ladybird reported an extension compatibility error despite the filter results.' >&2
        [[ $linked == OFF ]] || exit 1
    fi
}
run_checks ladybird-tests engines
if [[ $linked == ON ]]; then
    run_checks ladybird-comparison web
    run_checks ladybird-profiles web
fi
