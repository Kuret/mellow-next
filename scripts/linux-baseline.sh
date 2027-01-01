#!/usr/bin/env bash
# Build the four desktop tools against an older distribution, offline.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
if [[ $# != 1 || $(uname -sm) != 'Linux x86_64' ]]; then
    echo 'Usage on x64 Linux: scripts/linux-baseline.sh /path/to/debian-12-root' >&2
    exit 2
fi
root=$(realpath -e -- "$1")
if [[ ! -f $root/etc/debian_version ]] || ! grep -q '^12\.' "$root/etc/debian_version"; then
    echo 'Choose an unpacked Debian 12 root directory.' >&2
    exit 1
fi

obj="$PWD/target/linux-compat"
rust=$(rustc --print sysroot)
registry=${CARGO_HOME:-"$HOME/.cargo"}/registry
mkdir -p "$obj"/{bin,cargo/registry}
sources=()
for f in Cargo.toml Cargo.lock crates vendor helpers artwork docs scripts; do
    sources+=(--ro-bind "$PWD/$f" "/mnt/$f")
done

# Give the isolated builder a source label without mounting the checkout metadata.
if [[ -e .git ]] && revision=$(git rev-parse --verify HEAD); then
    sources+=(--setenv MELLOW_BUILD_REVISION "$revision")
fi

# Pass only the four public release inputs into the offline build. Include
# the digest in the path so Cargo also notices a root exchanged in place
# with the same mtime. No access to its directory or signing keys is needed.
if [[ -v MELLOW_RELEASE_ROOT || -v MELLOW_RELEASE_URL || -v MELLOW_RELEASE_CHANNEL || -v MELLOW_RELEASE_BUILD ]]; then
    if [[ -v MELLOW_TRIAL || ${MELLOW_RELEASE_ROOT:-} != /* || ! -f ${MELLOW_RELEASE_ROOT:-} ||
          -z ${MELLOW_RELEASE_URL:-} || -z ${MELLOW_RELEASE_CHANNEL:-} || -z ${MELLOW_RELEASE_BUILD:-} ]]; then
        echo 'For a personal release, set all four release variables and unset MELLOW_TRIAL.' >&2
        exit 1
    fi
    hash=$(sha256sum < "$MELLOW_RELEASE_ROOT")
    anchor="/opt/mellow-root-${hash%% *}.json"
    sources+=(
        --ro-bind "$MELLOW_RELEASE_ROOT" "$anchor"
        --setenv MELLOW_RELEASE_ROOT "$anchor"
        --setenv MELLOW_RELEASE_URL "$MELLOW_RELEASE_URL"
        --setenv MELLOW_RELEASE_CHANNEL "$MELLOW_RELEASE_CHANNEL"
        --setenv MELLOW_RELEASE_BUILD "$MELLOW_RELEASE_BUILD"
    )
fi

# Keep host configuration, build artifacts and local Cargo credentials out.
exec bwrap --die-with-parent --clearenv --unshare-all --new-session \
    --ro-bind "$root" / --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run \
    --dir /tmp/home --tmpfs /mnt --tmpfs /opt --tmpfs /var/tmp \
    --ro-bind "$rust" /opt/rust --bind "$obj/cargo" /var/tmp/cargo \
    --ro-bind "$registry/index" /var/tmp/cargo/registry/index \
    --ro-bind "$registry/cache" /var/tmp/cargo/registry/cache \
    "${sources[@]}" --bind "$obj/bin" /mnt/target --chdir /mnt \
    --setenv CARGO_HOME /var/tmp/cargo --setenv HOME /tmp/home \
    --setenv PATH /opt/rust/bin:/usr/bin:/bin:/usr/sbin:/sbin \
    --setenv MELLOW_DESKTOP_FEATURES "${MELLOW_CHROMIUM_UBO_WORK:+mellow-desktop/bundled-ubo}" \
    --setenv LANG C.UTF-8 --setenv CARGO_BUILD_JOBS "${CARGO_BUILD_JOBS:-7}" \
    /bin/bash -es <<'BUILD'
cargo build --offline --locked --release -p mellow-desktop -p mellow-lab -p mellow-relay --features "$MELLOW_DESKTOP_FEATURES"
cargo build --offline --locked --release -p mellow-sync --features restore --bin mellow-rescue
BUILD
