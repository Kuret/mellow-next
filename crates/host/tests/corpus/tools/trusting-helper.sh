#!/usr/bin/env bash
# replay.sh puts this in front of a browser helper. It adds the root of this
# one run to the helper's disposable home or profile, and then becomes the
# helper.
set -euo pipefail
seed() {
    mkdir -p "$1"
    [[ -e $1/cert9.db ]] || cp @nss/* "$1/"
}
previous=
for argument; do
    [[ $previous != -profile && $previous != --profile ]] || seed "$argument"
    previous=$argument
done
[[ -z ${HOME:-} ]] || seed "$HOME/.pki/nssdb"
export LD_LIBRARY_PATH="$(dirname @helper)${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec @helper "$@"
