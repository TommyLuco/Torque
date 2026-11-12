#!/usr/bin/env bash
set -u
PIDFILE=/tmp/torque-proxy.pid
if [[ -f "$PIDFILE" ]]; then
  PID="$(cat "$PIDFILE")"
  if kill -0 "$PID" 2>/dev/null; then
    kill -TERM "$PID" && echo "stopped Torque proxy pid $PID"
  else
    echo "proxy pid $PID not running"
  fi
  rm -f "$PIDFILE"
else
  echo "no pid file"
fi
