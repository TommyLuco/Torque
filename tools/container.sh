#!/bin/bash
# Run a command in the pinned Debian 12 build image (glibc 2.36).
#
#   tools/container.sh cargo build --release
#   tools/container.sh bash tools/build-daemons.sh
#
# The host needs podman and network access for the first run. The Rust
# toolchain lives in a named volume, so repeat builds are fast.
set -euo pipefail

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
IMAGE="${TORQUE_BUILD_IMAGE:-docker.io/library/debian:12}"
# The default volume names predate the rename to Torque: reusing them keeps
# the toolchain that is already downloaded instead of fetching it again.
VOLUME="${TORQUE_BUILD_VOLUME:-ffblab-build-cargo}"
RUSTUP_VOLUME="${TORQUE_RUSTUP_VOLUME:-ffblab-build-rustup}"

podman run --rm \
    --security-opt label=disable \
    -v "$ROOT:/src" \
    -v "$VOLUME:/root/.cargo" \
    -v "$RUSTUP_VOLUME:/root/.rustup" \
    -e CARGO_HOME=/root/.cargo \
    -e RUSTUP_HOME=/root/.rustup \
    -w /src \
    "$IMAGE" \
    /src/tools/in-container.sh "$@"
