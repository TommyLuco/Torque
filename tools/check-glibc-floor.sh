#!/bin/bash
# Fail when a shipped binary needs a newer glibc than the release baseline.
#
# Baseline: GLIBC_2.35, the oldest desktop the README promises (Ubuntu 22.04).
# The build image is Debian 12 (glibc 2.36), so linking there is fine only while
# the highest version actually referenced stays at 2.35 or below; the check
# reports that highest version for every binary.
set -euo pipefail

max_major="${TORQUE_GLIBC_MAJOR:-2}"
max_minor="${TORQUE_GLIBC_MINOR:-35}"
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
