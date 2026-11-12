#!/bin/bash
# Build/test entry point used *inside* the pinned Debian 12 container.
# Users never run this; tools/container.sh calls it.
#
# It installs the toolchain once into a podman volume, then runs the command
# it was given. Nothing here is shipped.
set -euo pipefail

if ! command -v cargo >/dev/null 2>&1; then
    echo "== installing build toolchain (first run only) =="
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends \
        ca-certificates curl gcc libc6-dev make file binutils python3 >/dev/null
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o /tmp/rustup.sh
    sh /tmp/rustup.sh -y --default-toolchain stable --profile minimal >/dev/null
fi
# shellcheck disable=SC1091
. /root/.cargo/env

exec "$@"
