#!/usr/bin/env bash
# build.sh GOOS GOARCH /absolute/path/to/mellow-passwords
set -euo pipefail
[[ $# = 3 && $3 = /* ]] || exit 2
cd "$(dirname "$0")"
export GOWORK=off GOENV=off GOTOOLCHAIN=local GOFLAGS='' GOTELEMETRY=off
[[ $(go env GOVERSION) = go1.25.14 ]] || { echo 'Go 1.25.14 required' >&2; exit 1; }
scratch=$(mktemp -d "${TMPDIR:-/var/tmp}/passwords.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
export TMPDIR="$scratch"
export GOOS=$1 GOARCH=$2 CGO_ENABLED=1
ldflags="-s -w"
case "$GOOS/$GOARCH" in
    windows/amd64) export CGO_ENABLED=0; ldflags+=" -H=windowsgui" ;;
    linux/amd64|linux/arm64|darwin/amd64|darwin/arm64) ;;
    *) exit 2 ;;
esac
if [[ $CGO_ENABLED = 1 && "$GOOS/$GOARCH" != "$(go env GOHOSTOS)/$(go env GOHOSTARCH)" ]]; then
    arch=aarch64
    if [[ $GOARCH = amd64 ]]; then arch=x86_64; fi
    if [[ $GOOS = darwin ]]; then
        export CC="zig cc -target $arch-macos"
        python3 darwin-stubs.py "$(go env GOROOT)" "$scratch"
        export CGO_LDFLAGS="-L$scratch -F$scratch"
    else
        export CC="zig cc -target $arch-linux-gnu.2.30"
    fi
fi
go build -p 4 -mod=readonly -buildvcs=false -tags desktop -trimpath -ldflags "$ldflags" -o "$3" .
