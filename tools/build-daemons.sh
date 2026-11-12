#!/bin/bash
# Build the two C daemons reproducibly and place them where the Rust build
# embeds them from. Run inside the Debian 12 container:
#
#   tools/container.sh bash tools/build-daemons.sh
#
# The sources live in spike/ and are copied before they are compiled, so the
# build never edits them in place.
#
# The daemons read LMU's shared memory through /proc/<pid>/mem, which the
# kernel refuses to a process inside a user namespace. They therefore run
# outside the private-/tmp namespace and are given per-user paths through the
# environment. The sources default to /tmp names, so this script compiles
# patched copies with an environment override and the old literal as the
# fallback; the force behaviour is untouched.
set -euo pipefail

here=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
spike="$here/spike"
out="$here/torque/vendor"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"

# --- telemetry: accept only a mapping that really contains LMU telemetry ---
python3 "$here/tools/patch-lmu-telemetry.py" \
    "$spike/lmu-telemetry.c" "$work/lmu-telemetry.c"
grep -q 'telem=+0x' "$work/lmu-telemetry.c"

# The tuning header is included from the sources, so its environment name
# (TORQUE_TUNE) has to come from the copy as well.
cp "$spike/torque-tune.h" "$work/torque-tune.h"

# --- virtual wheel proxy: per-user session file -----------------------------
sed \
    -e '/^#include "torque-tune.h"/a\
static const char *torque_session_path(void) {\
    const char *p = getenv("TORQUE_SESSION");\
    return (p && *p) ? p : "/tmp/torque-uinput.env";\
}' \
    -e 's|fopen("/tmp/torque-uinput.env", "w")|fopen(torque_session_path(), "w")|' \
    -e 's|unlink("/tmp/torque-uinput.env")|unlink(torque_session_path())|' \
    "$spike/uinput-ff-proxy.c" >"$work/uinput-ff-proxy.c"
grep -q 'TORQUE_SESSION' "$work/uinput-ff-proxy.c"
grep -q 'torque_session_path()' "$work/uinput-ff-proxy.c"

# The G29/ff_memless path ignores constant forces uploaded with direction 0.
python3 "$here/tools/patch-ff-proxy-direction.py" "$work/uinput-ff-proxy.c"
grep -q 'normalise_direction' "$work/uinput-ff-proxy.c"

# --- auto-center sidecar: per-user telemetry and pid files ------------------
sed \
    -e '/^#define TELEM_SNAPSHOT_PATH/i\
static const char *torque_telem_path(void) {\
    const char *p = getenv("TORQUE_TELEM");\
    return (p && *p) ? p : "/tmp/torque-telem";\
}\
static const char *torque_pid_path(void) {\
    const char *p = getenv("TORQUE_PIDFILE");\
    return (p && *p) ? p : "/tmp/torque-sidecar.pid";\
}' \
    -e 's|#define TELEM_SNAPSHOT_PATH "/tmp/torque-telem"|#define TELEM_SNAPSHOT_PATH torque_telem_path()|' \
    -e 's|fopen("/tmp/torque-sidecar.pid", "w")|fopen(torque_pid_path(), "w")|' \
    -e 's|unlink("/tmp/torque-sidecar.pid")|unlink(torque_pid_path())|' \
    "$spike/torque-auto.c" >"$work/torque-auto.c"
grep -q 'TORQUE_TELEM' "$work/torque-auto.c"
grep -q 'torque_telem_path()' "$work/torque-auto.c"
grep -q 'torque_pid_path()' "$work/torque-auto.c"

# The daemons and the Rust program share one set of environment names. Fail the
# build rather than ship a daemon that reads a variable nobody sets.
if grep -q 'FFBLAB_' "$work"/*.c "$work"/*.h; then
    echo "daemon sources still carry the old FFBLAB_* environment names" >&2
    exit 1
fi
grep -q 'TORQUE_TUNE' "$work/torque-tune.h"

gcc -O2 -Wall -Wextra -I"$work" -I"$spike" -o "$out/uinput-ff-proxy" \
    "$work/uinput-ff-proxy.c" "$work/lmu-telemetry.c" -lm
echo "built $out/uinput-ff-proxy (per-user session path, TORQUE_* environment)"

gcc -O2 -Wall -Wextra -I"$work" -I"$spike" -o "$out/torque-auto" \
    "$work/torque-auto.c" "$work/lmu-telemetry.c" -lm
echo "built $out/torque-auto (per-user telemetry and pid paths, TORQUE_* environment)"

# The daemons are embedded as-is, but their glibc floor is part of the release
# gate, so fail loudly here rather than after packaging.
"$here/tools/check-glibc-floor.sh" "$out/uinput-ff-proxy" "$out/torque-auto"
