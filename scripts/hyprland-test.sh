#!/usr/bin/env bash
# Test only the extracted browser, on a private GPU-backed Wayland display.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
ulimit -c 0
bin=${MELLOW_BIN:?Set MELLOW_BIN to the extracted Linux Mellow-Next directory.}
chromium=cef-ubo
[[ -d $bin/$chromium ]] || chromium=cef
for file in mellow-lab mellow-desktop $chromium/mellowcef gecko/firefox; do
    if [[ ! -x "$bin/$file" ]]; then
        printf 'Missing test component: %s\n' "$file" >&2
        exit 1
    fi
done
cargo build --locked -p mellow-wayland --example smoke-pointer --example smoke-ime
# shellcheck source=scripts/tests/hyprland.sh
source scripts/tests/hyprland.sh
runtime=()
bind_test_hyprland runtime
if [[ ${MELLOW_ACCELERATED:-} == shared ]]; then
    runtime+=(--setenv MELLOW_ACCELERATED shared)
    if [[ -n ${MELLOW_GECKO_RENDER_NODE:-} ]]; then
        [[ $MELLOW_GECKO_RENDER_NODE == "$MELLOW_TEST_RENDER_NODE" ]]
        runtime+=(--setenv MELLOW_GECKO_RENDER_NODE "$MELLOW_TEST_RENDER_NODE")
    fi
fi
if [[ -x "$bin/webkit/mellow-webkit" ]]; then
    runtime+=(--setenv MELLOW_WEBKIT /app/webkit/mellow-webkit)
fi
test_case=(scripts/browser-smoke.py)
launcher=(bwrap --die-with-parent --new-session --unshare-all)
if [[ ${1:-} == --registration ]]; then
    shift
    test_case=(scripts/linux-links.py)
elif [[ ${1:-} == --timing ]]; then
    shift
    trace=${1:?Choose a new JSONL file for the timing trace.}
    shift
    mode=${1:-}
    if [[ $mode == --netem || $mode == --shared-10mbit ]]; then
        shift
        # The outer command creates a new network namespace and checks it
        # has only loopback. Keep that network while dropping its privileges
        # before creating the remaining namespaces for the display.
        network=(scripts/with-netem.sh)
        if [[ $mode == --shared-10mbit ]]; then
            network+=("$mode")
            runtime+=(--setenv MELLOW_TEST_NETEM shared)
        else
            runtime+=(--setenv MELLOW_TEST_NETEM 1)
        fi
        launcher=("${network[@]}" setpriv --ambient-caps=-all --inh-caps=-all --bounding-set=-all "${launcher[@]}" --share-net)
    fi
    if [[ -e "$trace" || -L "$trace" ]]; then
        printf 'Choose a new file for the timing trace.\n' >&2
        exit 2
    fi
    stage=$(mktemp -d -- "$(dirname -- "$trace")/.mellow-timing.XXXXXXXX")
    # Keep partial traces on failure. Never overwrite another run.
    preserve_trace() {
        if [[ -f $stage/trace.jsonl ]]; then
            ln -T -- "$stage/trace.jsonl" "$trace" || return 1
        fi
        if [[ -f $stage/failure.png ]]; then
            ln -T -- "$stage/failure.png" "$trace.failed.png" || return 1
        fi
        rm -rf -- "$stage"
    }
    trap preserve_trace EXIT
    if [[ $mode == --handoff ]]; then
        shift
        launcher=(python3 scripts/with-handoff.py "$stage" setpriv --ambient-caps=-all --inh-caps=-all --bounding-set=-all "${launcher[@]}" --share-net)
        runtime+=(--setenv MELLOW_TEST_HANDOFF 1)
    fi
    runtime+=(--bind "$stage" /results)
    test_case=(scripts/browser-timing.py --trace /results/trace.jsonl --failure-frame /results/failure.png)
fi
"${launcher[@]}" --clearenv \
    --setenv LANG C.UTF-8 --setenv TMPDIR /tmp --setenv XDG_RUNTIME_DIR /tmp \
    --setenv PYTHONDONTWRITEBYTECODE 1 --setenv PYTHONUNBUFFERED 1 \
    --setenv MELLOW_BIN /app \
    --ro-bind /usr /usr --ro-bind /bin /bin --ro-bind /lib /lib --ro-bind-try /lib64 /lib64 \
    --ro-bind /etc/fonts /etc/fonts --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache \
    --ro-bind /etc/hosts /etc/hosts --ro-bind-try /etc/nsswitch.conf /etc/nsswitch.conf \
    --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --tmpfs /dev/shm \
    --ro-bind "$bin" /app --ro-bind "$PWD/scripts" /work/scripts --ro-bind "$PWD/artwork" /work/artwork \
    --ro-bind "$PWD/crates/lab/src/trial" /work/crates/lab/src/trial \
    --ro-bind "$PWD/crates/host/tests/web" /work/crates/host/tests/web \
    --ro-bind "$PWD/target/debug/examples/smoke-pointer" /work/target/debug/examples/smoke-pointer \
    --ro-bind "$PWD/target/debug/examples/smoke-ime" /work/target/debug/examples/smoke-ime \
    "${runtime[@]}" --chdir /work -- python3 "${test_case[@]}" "$@"
