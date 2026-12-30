#!/usr/bin/env bash
# Package the pinned snapshot and the engines of a tested Linux build.
# The resulting archive can run a local comparison without any compilers.
set -euo pipefail
umask 077
bin=${MELLOW_BIN:?Set MELLOW_BIN to the extracted Linux Mellow-Next directory.}
bin=$(cd "$bin" && pwd -P)
cd "$(dirname "$0")/.."
pins=helpers/ladybird/pins.json
root="$PWD/target/ladybird/$(jq -er '.snapshot.revision' "$pins")"
build="$root/src/Build/release"
vcpkg="$build/vcpkg_installed/x64-linux-dynamic/lib"
for exe in "$bin/cef/mellowcef" "$bin/gecko/firefox" "$bin/webkit/mellow-webkit" "$build/bin/mellow-ladybird"; do
    if [[ ! -x $exe ]]; then
        printf 'Missing test component: %s\n' "$exe" >&2
        exit 1
    fi
done
printf '%s  %s\n' "$(jq -er '.ublock.sha256' "$pins")" "$bin/ublock.xpi" | sha256sum --check
command -v patchelf >/dev/null
command -v zstd >/dev/null

dist=${MELLOW_DIST:-"$PWD/target/dist/ladybird"}
mkdir -p "$dist"
stage=$(mktemp -d "$dist/.stage.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
app="$stage/Mellow-Ladybird"
runtime="$app/runtime"
engine="$runtime/ladybird"
mkdir -p "$engine"/{bin,libexec,lib,share} "$app/scripts"

install -m700 "$build/bin/mellow-ladybird" "$engine/bin/"
python3 -B scripts/release_ladybird.py <"$engine/bin/mellow-ladybird"

# The site-only binary rejects the browser CLI and has no Ladybird store.
cargo build --locked --release -p mellow-desktop --features ladybird-site --target-dir target/ladybird/desktop
install -m700 target/ladybird/desktop/release/mellow-desktop "$runtime/"
if HOME="$stage" "$runtime/mellow-desktop" --check-engines >"$stage/check" 2>&1 ||
    ! grep -Fq 'Mellow-Ladybird --site' "$stage/check"; then
    echo 'Expected the offline comparison build.' >&2
    exit 1
fi

# CMake's build tree points at absolute paths. Give each program and
# Lagom library the same relative lookup used by upstream installs.
install -m700 "$build"/libexec/ladybird-* "$engine/libexec/"
origin=\$ORIGIN
for program in "$engine"/{bin,libexec}/*; do
    patchelf --set-rpath "$origin/../lib" "$program"
done
for lib in "$build"/lib/*.so* "$vcpkg"/*.so*; do
    [[ -f $lib && ! -L $lib ]] || continue
    name=$(patchelf --print-soname "$lib")
    [[ $name =~ ^lib[A-Za-z0-9._+-]+\.so(\.[0-9]+)*$ && ! -e $engine/lib/$name ]]
    install -m600 "$lib" "$engine/lib/$name"
    # Preserve the vcpkg binaries, including ICU's data layout.
    if [[ $lib == "$build"/lib/* ]]; then
        patchelf --set-rpath "$origin" "$engine/lib/$name"
    else
        path=$(patchelf --print-rpath "$lib")
        [[ -z $path || $path == "$origin" ]]
    fi
done
cp -a "$build/share/Lagom" "$engine/share/"
cp -a "$bin"/{cef,gecko,webkit,ublock.xpi} "$runtime/"
cp -a "$bin/credits" "$app/"
cp "$build/LICENSES.txt" "$app/credits/Ladybird.txt"
cp "$pins" helpers/ladybird/{ime,file,download,edit}-target.patch "$app/credits/"
install -m700 scripts/ladybird-launch.sh "$app/Mellow-Ladybird"
cp scripts/{ladybird-sandbox.sh,ladybird_site.py} "$app/scripts/"
cp helpers/ladybird/README.md "$app/"
mkdir "$app/example"
cp helpers/ladybird/example.html "$app/example/index.html"
cp artwork/stillwater.jpg "$app/example/"
if [[ -n $(find "$app" ! -type f ! -type d -print -quit) ]]; then
    echo 'The lab folder must contain only regular files and directories.' >&2
    exit 1
fi
(
    cd "$app"
    find . -type f ! -path ./SHA256SUMS -print0 | LC_ALL=C sort -z | xargs -0 sha256sum >SHA256SUMS
)
archive=Mellow-Ladybird-Linux-x64.tar.zst
tar --owner=0 --group=0 -C "$stage" -cf - Mellow-Ladybird | zstd -q -T2 -o "$stage/$archive"
(cd "$stage" && sha256sum "$archive" >"$archive.sha256")
mv -T "$stage/$archive" "$dist/$archive"
mv -T "$stage/$archive.sha256" "$dist/$archive.sha256"
printf 'Offline lab at %s\n' "$dist/$archive"
