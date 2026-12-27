#!/usr/bin/env bash
# All Secret Service calls in this test go to a private bus under a disposable home.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
cargo test --locked -p mellow-session --lib --no-run --message-format=json >"$root/build"
exe=$(python3 - "$root/build" <<'PY'
import json
import sys
with open(sys.argv[1]) as stream:
    (exe,) = (v["executable"] for v in map(json.loads, stream)
              if v.get("executable") and v["target"]["name"] == "mellow_session"
              and v["profile"]["test"])
    print(exe)
PY
)
mkdir -p "$root"/{home,data,run,config,keyring,empty}
head -c 36 /dev/urandom | base64 | tr -d '\n' >"$root/unlock"

for step in create restart missing; do
    data="$root/data"
    if [[ $step == missing ]]; then
        data="$root/empty"
    fi
    env -i HOME="$root/home" XDG_RUNTIME_DIR="$root/run" XDG_CONFIG_HOME="$root/config" \
        XDG_DATA_HOME="$data" MELLOW_PRIVATE_KEYRING="$root" MELLOW_KEYRING_STEP="$step" \
        PATH=/usr/bin:/bin LANG=C.UTF-8 timeout 40 dbus-run-session -- bash -seu -- "$exe" <<'BASH'
root=$MELLOW_PRIVATE_KEYRING
gnome-keyring-daemon --unlock --foreground --components=secrets \
    --control-directory="$root/keyring" <"$root/unlock" >"$root/daemon.log" 2>&1 &
daemon=$!
trap 'kill "$daemon" 2>/dev/null || true; wait "$daemon" || true' EXIT
for i in {1..100}; do
    if busctl --user status org.freedesktop.secrets >/dev/null 2>&1; then break; fi
    sleep .05
done
busctl --user status org.freedesktop.secrets >/dev/null
"$1" storage::linux::tests::isolated_secret_service --exact --ignored
BASH
done
