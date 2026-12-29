#!/usr/bin/env bash
# The source driver and the standalone lab use the same private mounts.
site_graphics() {
    local -n options=$1
    if [[ -n ${MELLOW_TEST_WEBKIT_LIBDIR:-} ]]; then
        options+=(--overlay-src /usr/lib --overlay-src "$MELLOW_TEST_WEBKIT_LIBDIR" --ro-overlay /usr/lib)
    fi
    if [[ -n ${MELLOW_TEST_SWRAST:-} ]]; then
        options+=(--ro-bind "$MELLOW_TEST_SWRAST/lib/libvulkan_lvp.so" /graphics/libvulkan_lvp.so
            --ro-bind "$MELLOW_TEST_SWRAST/share/vulkan/icd.d/lvp_icd.json" /graphics/lvp_icd.json
            --setenv LD_LIBRARY_PATH /graphics --setenv VK_DRIVER_FILES /graphics/lvp_icd.json)
    fi
}

window_sandbox() {
    local -n result=$1
    local bin=$2 desktop=$3 helper=$4 xpi=$5
    shift 5
    result+=(bwrap --die-with-parent --new-session --unshare-all --clearenv
        --setenv PATH /usr/bin:/bin --setenv LANG C.UTF-8 --setenv HOME /tmp --setenv TMPDIR /tmp
        --setenv XDG_RUNTIME_DIR /tmp --setenv PYTHONDONTWRITEBYTECODE 1 --setenv PYTHONUNBUFFERED 1
        --setenv MELLOW_LADYBIRD "$helper"
        --setenv MELLOW_BIN /app --setenv MELLOW_CEF_OSR /app/cef/mellowcef
        --setenv MELLOW_WEBKIT /app/webkit/mellow-webkit
        --ro-bind /usr /usr --ro-bind /bin /bin --ro-bind /lib /lib --ro-bind-try /lib64 /lib64
        --ro-bind /etc/fonts /etc/fonts --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache
        --ro-bind /etc/hosts /etc/hosts --ro-bind-try /etc/nsswitch.conf /etc/nsswitch.conf
        --dir /sys/block --dir /sys/bus --dir /sys/class --dir /sys/dev --dir /sys/devices
        --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /dev/shm
        --ro-bind-try "$bin/cef" /app/cef --ro-bind-try "$bin/gecko" /app/gecko --ro-bind-try "$bin/webkit" /app/webkit
        --ro-bind "$xpi" /mellow-fixture/ublock.xpi
        --ro-bind "$desktop" /app/mellow-desktop "$@")
}
