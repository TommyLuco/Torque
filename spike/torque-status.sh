#!/usr/bin/env bash
set -u
PIDFILE=/tmp/torque-proxy.pid
ENVFILE=/tmp/torque-uinput.env
if [[ -f "$PIDFILE" ]] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; then
  echo "Torque proxy: RUNNING (pid $(cat "$PIDFILE"))"
else
  echo "Torque proxy: NOT RUNNING"
  exit 1
fi
echo "--- session ---"; cat "$ENVFILE" 2>&1
echo "--- last Torque activity ---"; tail -8 /tmp/torque-uinput.log 2>&1
