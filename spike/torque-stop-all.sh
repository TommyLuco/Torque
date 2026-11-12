#!/usr/bin/env bash
# Stop LMU and the Torque bridge without touching Steam or other games.
set -u
HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=torque-lib.sh
source "$HERE/torque-lib.sh"

echo "Stopping LMU..."
torque_stop_name 'Le Mans Ultimat'

echo "Stopping Torque sidecar..."
torque_stop_pidfile /tmp/torque-sidecar.pid torque-auto
torque_stop_name torque-auto

echo "Stopping Torque proxy..."
torque_stop_pidfile /tmp/torque-proxy.pid uinput-ff-proxy
torque_stop_name uinput-ff-proxy

rm -f /tmp/torque-uinput.env /tmp/torque-sidecar.pid /tmp/torque-proxy.pid
echo "Torque stopped."
