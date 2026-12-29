# shellcheck shell=bash
# Let an offline test use one DRM render node, never a physical seat.
bind_test_render_node() {
    local -n render_options=$1
    local node=${MELLOW_TEST_RENDER_NODE:?Set MELLOW_TEST_RENDER_NODE to a DRM render node.}
    if [[ ! $node =~ ^/dev/dri/renderD[0-9]+$ || ! -c $node || -L $node || ! -w $node ]]; then
        printf 'Cannot use the requested render node.\n' >&2
        return 1
    fi
    render_options+=(
        --setenv MELLOW_TEST_RENDER_NODE "$node"
        --ro-bind /sys /sys --dev-bind "$node" "$node"
    )
}
