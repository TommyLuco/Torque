#!/usr/bin/env bash
# Start or restart the Torque sidecar for the active profile.
# The sidecar is only meaningful for wheels whose driver needs the bridge to
# synthesise textures or the auto-center; torque-wheels.py says whether it does.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
cd "$HERE/.."
# shellcheck source=torque-lib.sh
source "$HERE/torque-lib.sh"

[[ -x ./spike/torque-auto ]] || { echo "missing executable: ./spike/torque-auto" >&2; exit 1; }

if ! RESOLVED="$(python3 "$HERE/torque-wheels.py" --env)"; then
  echo "sidecar: could not resolve a wheel and profile" >&2
  exit 1
fi
while IFS= read -r line; do
  if [[ -z "$line" ]]; then
    continue
  fi
  eval "export $line"
done <<<"$RESOLVED"

PIDFILE=/tmp/torque-sidecar.pid
# Stop the previous sidecar (if any) before starting the retuned one.
torque_stop_pidfile "$PIDFILE" torque-auto || true

if [[ "${SIDECAR:-1}" != "1" ]]; then
  echo "sidecar: not needed for profile '$PROFILE' (driver renders effects itself)"
  exit 0
fi

TORQUE_TUNE="$TUNE" \
TORQUE_AUTO_EVENT="$PHYS_EVENT" \
TORQUE_AUTOCENTER_MODE="$AUTOCENTER_MODE" \
TORQUE_TEXTURES="$TEXTURES" \
TORQUE_AC_SIGN="$AC_SIGN" \
TORQUE_GAIN_OWNER="$GAIN_OWNER" \
TORQUE_HARDWARE_AUTOCENTER="$HARDWARE_AUTOCENTER" \
setsid nohup ./spike/torque-auto >/tmp/torque-auto.log 2>&1 &
PID=$!
echo "$PID" >"$PIDFILE"
sleep 0.2
if ! kill -0 "$PID" 2>/dev/null; then
  echo "sidecar failed to start; see /tmp/torque-auto.log" >&2
  rm -f "$PIDFILE"
  exit 1
fi
