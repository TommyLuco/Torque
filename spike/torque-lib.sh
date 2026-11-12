#!/usr/bin/env bash
# Shared helpers for the Torque shell scripts. Source this file; it only
# defines functions.
#
# All process discovery reads /proc directly. pgrep/pkill are not reliably
# present inside the Steam Linux Runtime, and process names are truncated to
# 15 characters there anyway.

torque_comm() {
  cat "/proc/$1/comm" 2>/dev/null || true
}

# Print matching pids, one per line. Exact comm match unless prefix is 1.
torque_pids_for() {
  local want="$1" prefix="${2:-0}" entry comm
  for entry in /proc/[0-9]*; do
    [[ -r "$entry/comm" ]] || continue
    read -r comm <"$entry/comm" || continue
    if [[ "$prefix" == 1 ]]; then
      [[ "$comm" == "$want"* ]] && echo "${entry#/proc/}"
    else
      [[ "$comm" == "$want" ]] && echo "${entry#/proc/}"
    fi
  done
}

torque_proc_running() {
  [[ -n "$(torque_pids_for "$1" "${2:-0}")" ]]
}

# Terminate one pid, but only if it still runs the expected program.
torque_stop_pid() {
  local pid="${1:-}" comm="${2:-}" tries="${3:-50}"
  [[ -n "$pid" ]] || return 0
  [[ "$(torque_comm "$pid")" == "$comm" ]] || return 0
  kill -TERM "$pid" 2>/dev/null || return 0
  for _ in $(seq 1 "$tries"); do
    kill -0 "$pid" 2>/dev/null || return 0
    sleep 0.1
  done
  kill -KILL "$pid" 2>/dev/null || true
}

# Stop whatever a pid file points at, then remove the stale file.
torque_stop_pidfile() {
  local file="$1" comm="$2" pid
  [[ -f "$file" ]] || return 0
  pid="$(cat "$file" 2>/dev/null || true)"
  rm -f "$file"
  torque_stop_pid "$pid" "$comm" 50
}

# Stop every process with this exact name.
torque_stop_name() {
  local name="$1" pid
  while read -r pid; do
    [[ -n "$pid" ]] && torque_stop_pid "$pid" "$name" 80
  done < <(torque_pids_for "$name")
}
