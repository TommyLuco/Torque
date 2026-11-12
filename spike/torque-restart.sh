#!/usr/bin/env bash
# Restart part of the Torque stack without touching Torque itself.
#   torque-restart.sh bridge   proxy + sidecar, from the saved tuning
#   torque-restart.sh lmu      quit LMU and cold-start it through the bridge
#   torque-restart.sh all      same as lmu, bridge included
set -uo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=torque-lib.sh
source "$HERE/torque-lib.sh"

SESSION_ENV="${TORQUE_SESSION:-/tmp/torque-uinput.env}"
PROXY_PIDFILE=/tmp/torque-proxy.pid
SIDECAR_PIDFILE=/tmp/torque-sidecar.pid
SESSION_LOG=/tmp/torque-session.log

# Pid files can be stale (a crash, or a start through the Steam wrapper), so
# fall back to scanning /proc by the exact process name.
stop_one() {
  local pidfile="$1" comm="$2" pid
  torque_stop_pidfile "$pidfile" "$comm"
  while read -r pid; do
    [[ -n "$pid" ]] && torque_stop_pid "$pid" "$comm" 30
  done < <(torque_pids_for "$comm")
}

stop_bridge() {
  stop_one "$PROXY_PIDFILE" uinput-ff-proxy
  stop_one "$SIDECAR_PIDFILE" torque-auto
  rm -f "$SESSION_ENV"
}

stop_lmu() {
  local pid
  pid="$(torque_pids_for 'Le Mans Ultima' 1 | head -n 1)"
  [[ -n "${pid:-}" ]] || return 0
  echo "stopping LMU (pid $pid)"
  kill -TERM "$pid" 2>/dev/null || true
  for _ in $(seq 1 120); do
    kill -0 "$pid" 2>/dev/null || return 0
    sleep 0.1
  done
  echo "LMU did not exit; terminating it"
  kill -KILL "$pid" 2>/dev/null || true
  sleep 0.5
}

start_session() {
  # The cold-start script insists on a stopped bridge, so it always runs after
  # stop_bridge. It also restores the G29 profile and starts the proxy itself.
  echo "starting LMU through the bridge"
  setsid nohup "$HERE/torque-session.sh" >>"$SESSION_LOG" 2>&1 &
}

case "${1:-bridge}" in
  bridge)
    stop_bridge
    "$HERE/torque-ensure.sh"
    ;;
  lmu | all)
    stop_lmu
    stop_bridge
    start_session
    ;;
  *)
    echo "usage: $(basename "$0") [bridge|lmu|all]" >&2
    exit 2
    ;;
esac
