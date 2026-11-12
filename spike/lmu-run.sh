#!/usr/bin/env bash
# Run the game with only the virtual wheel visible.
#
# Every node comes from the running bridge's session file: the bridge reports
# the wheel it actually opened, its hidraw and joystick nodes, so no wheel is
# named here.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
SESSION="${TORQUE_SESSION:-/tmp/torque-uinput.env}"

# Steam can launch this wrapper directly. Make the bridge self-starting so the
# game does not depend on Torque being open or having launched the game.
if [[ ! -f "$SESSION" ]]; then
  "$HERE/torque-ensure.sh"
fi
if [[ ! -f "$SESSION" ]]; then
  echo "Torque proxy is not running (missing $SESSION)" >&2
  exit 1
fi
# shellcheck disable=SC1090
source "$SESSION"

PHYS_EVENT="${PHYS_EVENT:?missing PHYS_EVENT in session file}"
VIRT_EVENT="${VIRT_EVENT:?missing VIRT_EVENT in session file}"

args=(--dev-bind / / --die-with-parent)
# Hide the real wheel's evdev node, expose the virtual wheel.
args+=(--tmpfs /dev/input)
for n in /dev/input/event*; do
  [[ -e "$n" ]] || continue
  [[ "$n" == "$PHYS_EVENT" ]] && continue
  [[ "$n" == "$VIRT_EVENT" ]] && continue
  hidden=0
  for h in ${PHYS_HIDE:-}; do
    [[ "$n" == "$h" ]] && hidden=1 && break
  done
  [[ "$hidden" == 1 ]] && continue
  args+=(--dev-bind "$n" "$n")
done
args+=(--dev-bind "$VIRT_EVENT" "$VIRT_EVENT")
for n in /dev/input/mice /dev/input/mouse*; do
  [[ -e "$n" ]] && args+=(--dev-bind "$n" "$n")
done
# Mask the wheel's own HID node when the bridge knows it, so vendor tools and
# the game cannot bypass the bridge.
if [[ -n "${PHYS_HIDRAW:-}" && -e "$PHYS_HIDRAW" ]]; then
  args+=(--dev-bind /dev/null "$PHYS_HIDRAW")
fi
# Keep every joystick node except the physical wheel's own.
for n in /dev/input/js*; do
  [[ -e "$n" ]] || continue
  if [[ -n "${PHYS_JS:-}" && "$n" == "$PHYS_JS" ]]; then
    continue
  fi
  args+=(--dev-bind "$n" "$n")
done

BWRAP="${TORQUE_BWRAP:-}"
if [[ -z "$BWRAP" ]]; then
  if [[ -x /run/host/usr/bin/bwrap ]]; then BWRAP=/run/host/usr/bin/bwrap; else BWRAP=bwrap; fi
fi
exec "$BWRAP" "${args[@]}" "$@"
