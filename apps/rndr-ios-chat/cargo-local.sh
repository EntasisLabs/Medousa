#!/bin/sh
set -eu
cd "$(dirname "$0")"
# URL rewrite is limited to this Cargo process. Cargo.lock retains the public URL.
if [ -n "${RNDR_REPO:-}" ]; then
    repo=$(cd "$RNDR_REPO" && pwd)
    git -C "$repo" cat-file -e '8ff42932f428ac251104386b79b85d7ad823049a^{commit}'
    export CARGO_NET_GIT_FETCH_WITH_CLI=true
    export GIT_CONFIG_COUNT=1
    export GIT_CONFIG_KEY_0="url.file://$repo.insteadOf"
    export GIT_CONFIG_VALUE_0=https://github.com/EntasisLabs/rndr.git
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
exec cargo "$@"
