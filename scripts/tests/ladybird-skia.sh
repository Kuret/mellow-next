# shellcheck shell=bash
# Ladybird's pinned Skia pairs HOST_WRITE with ALL_COMMANDS for GENERAL
# images. A host operation runs outside the queue. Include HOST explicitly
# when Skia builds that barrier. Keep the upstream checkout and SDK intact.
ladybird_skia_path() {
    local digest
    digest=$(sha256sum <helpers/ladybird/skia-host-stage.patch)
    printf '%s/skia-%s.so\n' "$1" "${digest%% *}"
}

build_ladybird_skia() (
    local output node overlay
    output=$(ladybird_skia_path "$1")
    node="$2/skia"
    overlay="$2/ports"
    if [[ -s $output ]]; then
        exit 0
    fi
    # Reuse the exact manifest, triplet and binary cache of the snapshot.
    # This is the only dependency with a different build hash.
    mkdir -p "$node" "$overlay"
    cp -R "$1/src/Meta/CMake/vcpkg/overlay-ports/skia" "$overlay/"
    cp helpers/ladybird/skia-host-stage.patch "$overlay/skia/"
    sed -i '/^    PATCHES$/a\        skia-host-stage.patch' "$overlay/skia/portfile.cmake"
    grep -Fq '        skia-host-stage.patch' "$overlay/skia/portfile.cmake"
    cd "$1/src" || exit 1
    cp Build/release/vcpkg-deps/skia/{vcpkg.json,build-vcpkg-variables.cmake} "$node"
    export VCPKG_BINARY_SOURCES="clear;files,$PWD/Build/caches/vcpkg-binary-cache,readwrite"
    export X_VCPKG_ASSET_SOURCES="clear;x-azurl,https://vcpkg-assets.ladybird.org/source-assets/,,read"
    "${VCPKG_ROOT:?}/vcpkg" install --triplet=x64-linux-dynamic --host-triplet=x64-linux-dynamic \
        --overlay-triplets="$PWD/Meta/CMake/vcpkg/release-triplets" --no-print-usage \
        --overlay-ports="$overlay" --overlay-ports="$PWD/Meta/CMake/vcpkg/overlay-ports" \
        --x-manifest-root="$node" --x-install-root="$node/vcpkg_installed" \
        --x-packages-root="$node/packages" --x-buildtrees-root="$node/buildtrees" \
        --clean-buildtrees-after-build --clean-packages-after-build
    local lib=vcpkg_installed/x64-linux-dynamic/lib/libskia.so
    test -s "$node/$lib"
    if cmp -s "Build/release/$lib" "$node/$lib"; then
        echo 'The rebuilt Skia library matches the stock library.' >&2
        exit 1
    fi
    cp "$node/$lib" "$node/library"
    mv -T "$node/library" "$output"
)

# Bind after the unmodified lib directory. Only the GPU lab sees this build.
bind_ladybird_skia() {
    local -n bindings=$1
    local library
    library=$(ladybird_skia_path "$2")
    if [[ ! -s $library ]]; then
        echo 'Build the Ladybird snapshot with MELLOW_TEST_RENDER_NODE set first.' >&2
        return 1
    fi
    bindings+=(--ro-bind "$library" "$2/src/Build/release/vcpkg_installed/x64-linux-dynamic/lib/libskia.so")
}
