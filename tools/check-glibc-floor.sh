#!/bin/bash
# Fail when a shipped binary needs a newer glibc than the release baseline.
#
# Baseline: GLIBC_2.36 (Debian 12). Ubuntu 22.04 ships 2.35, so the real gate
# is 2.35 for anything we claim runs there; the build image pins 2.36 and the
# check reports the highest version actually referenced.
set -euo pipefail

max_major="${TORQUE_GLIBC_MAJOR:-2}"
max_minor="${TORQUE_GLIBC_MINOR:-36}"
status=0

for bin in "$@"; do
    if [[ ! -f "$bin" ]]; then
        echo "missing binary: $bin" >&2
        status=1
        continue
    fi
    highest="$(readelf --version-info "$bin" 2>/dev/null |
        grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' |
        sort -t. -k1,1n -k2,2n -u | tail -n 1)"
    if [[ -z "$highest" ]]; then
        echo "$(basename "$bin"): no glibc version references (static?)"
        continue
    fi
    major="${highest%%.*}"
    minor="${highest#*.}"
    if (( major > max_major || (major == max_major && minor > max_minor) )); then
        echo "$(basename "$bin"): needs GLIBC_$highest (baseline $max_major.$max_minor)" >&2
        status=1
    else
        echo "$(basename "$bin"): GLIBC_$highest <= $max_major.$max_minor"
    fi
done

exit "$status"
