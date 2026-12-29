# shellcheck shell=bash
# Used only with a fresh PID, network, mount and user namespace. Neither
# compositor needs a display connector, input device or host session bus.
bind_test_hyprland() {
    local -n options=$1
    local keyboard account identity
    # shellcheck source=scripts/tests/render-node.sh
    source scripts/tests/render-node.sh
    bind_test_render_node "$1"
    keyboard=$(type -P wtype)
    exec {account}<<<"lab:x:$(id -u):$(id -g):Lab:/tmp/home:/bin/sh"
    exec {identity}<<<"$(tr -d '-' </proc/sys/kernel/random/uuid)"
    options+=(
        --setenv MELLOW_TEST_HYPRLAND 1
        --dir /tmp/home --setenv HOME /tmp/home
        --ro-bind "$keyboard" /tmp/tools/wtype --setenv PATH /tmp/tools:/usr/bin:/bin
        --ro-bind-data "$account" /etc/passwd --ro-bind-data "$identity" /etc/machine-id
        --ro-bind /etc/os-release /etc/os-release --ro-bind /etc/dbus-1 /etc/dbus-1
        --ro-bind-try /etc/xdg /etc/xdg
    )
    # A test host may have WebKitGTK in a staged package directory.
    if [[ -n ${MELLOW_TEST_WEBKIT_LIBDIR:-} ]]; then
        options+=(--overlay-src /usr/lib --overlay-src "$MELLOW_TEST_WEBKIT_LIBDIR" --ro-overlay /usr/lib)
    fi
}
