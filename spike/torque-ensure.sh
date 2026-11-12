#!/usr/bin/env bash
# Make the Torque bridge available before the game starts.
# Idempotent: safe to call when the proxy/sidecar are already running.
# This deliberately never starts the Torque GUI.
#
# No wheel is named here. torque-wheels.py finds the force-feedback device, picks
# the profile for it, and publishes the node paths, the identity the game should
# see and the correction backend that profile needs.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
cd "$HERE/.."
# shellcheck source=torque-lib.sh
source "$HERE/torque-lib.sh"

SESSION_ENV="${TORQUE_SESSION:-/tmp/torque-uinput.env}"
PROXY_LOG=/tmp/torque-uinput.log
PROXY_PIDFILE=/tmp/torque-proxy.pid

# Read /proc directly instead of relying on pgrep being present inside the
# Steam Linux Runtime container.
proxy_running() { torque_proc_running uinput-ff-proxy; }
sidecar_running() { torque_proc_running torque-auto; }

# --env resolves the device and also materialises the profile's tuning file, so
# a profile switch reaches both daemons without a rebuild.
if ! RESOLVED="$(python3 "$HERE/torque-wheels.py" --env)"; then
  echo "Torque: could not resolve a wheel and profile (is the wheel connected?)" >&2
  exit 1
fi
while IFS= read -r line; do
  if [[ -z "$line" ]]; then
    continue
  fi
  eval "export $line"
done <<<"$RESOLVED"

[[ -e /dev/uinput ]] || { echo "Torque: /dev/uinput is missing" >&2; exit 1; }
if [[ -z "${PHYS_EVENT:-}" || ! -e "${PHYS_EVENT}" ]]; then
  echo "Torque: wheel device ${PHYS_EVENT:-<none>} is not present" >&2
  exit 1
fi
echo "Torque: profile '$PROFILE' on $PHYS_EVENT (${WHEEL_DRIVER:-unknown driver})"

if ! proxy_running; then
  rm -f "$SESSION_ENV"
  echo "Torque: starting proxy"
  TORQUE_TUNE="$TUNE" \
  TORQUE_PROFILE="$PROFILE" \
  TORQUE_PHYS_EVENT="$PHYS_EVENT" \
  TORQUE_PHYS_HIDRAW="$PHYS_HIDRAW" \
  TORQUE_PHYS_JS="$PHYS_JS" \
  TORQUE_PHYS_HIDE="${PHYS_HIDE:-}" \
  TORQUE_VIRT_NAME="$VIRT_NAME" \
  TORQUE_VIRT_VENDOR="$VIRT_VENDOR" \
  TORQUE_VIRT_PRODUCT="$VIRT_PRODUCT" \
  TORQUE_GAIN_OWNER="$GAIN_OWNER" \
  TORQUE_SPEED_COMP="$SPEED_COMP" \
  setsid nohup ./spike/uinput-ff-proxy "$PHYS_EVENT" >"$PROXY_LOG" 2>&1 &
  PROXY_PID=$!
  echo "$PROXY_PID" >"$PROXY_PIDFILE"

  for _ in $(seq 1 100); do
    if ! kill -0 "$PROXY_PID" 2>/dev/null; then
      echo "Torque: proxy exited during startup" >&2
      tail -20 "$PROXY_LOG" >&2 || true
      exit 1
    fi
    [[ -f "$SESSION_ENV" ]] && break
    sleep 0.1
  done
  if [[ ! -f "$SESSION_ENV" ]]; then
    echo "Torque: proxy did not create $SESSION_ENV" >&2
    tail -20 "$PROXY_LOG" >&2 || true
    exit 1
  fi
else
  # A proxy started for a different wheel/profile cannot be used by the sandbox
  # wrapper, which reads the nodes from the session file.
  [[ -f "$SESSION_ENV" ]] || {
    echo "Torque: proxy is running without $SESSION_ENV; stop it first" >&2
    exit 1
  }
fi

if [[ "${SIDECAR:-1}" == "1" ]]; then
  if ! sidecar_running; then
    echo "Torque: starting sidecar"
    ./spike/torque-sidecar.sh
  fi
else
  # A profile that needs no correction layer must not leave the previous one
  # running: its textures would fight the driver's own effects.
  torque_stop_pidfile /tmp/torque-sidecar.pid torque-auto || true
  torque_stop_name torque-auto || true
fi

proxy_running || { echo "Torque: proxy is not running" >&2; exit 1; }
if [[ "${SIDECAR:-1}" == "1" ]]; then
  sidecar_running || { echo "Torque: sidecar is not running" >&2; exit 1; }
fi
[[ -f "$SESSION_ENV" ]] || { echo "Torque: session file is missing" >&2; exit 1; }

# shellcheck disable=SC1090
source "$SESSION_ENV"
echo "Torque: bridge ready on ${VIRT_EVENT:-unknown virtual event}"
