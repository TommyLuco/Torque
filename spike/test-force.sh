#!/usr/bin/env bash
set -euo pipefail
ENVFILE=/tmp/torque-uinput.env
if [[ ! -f "$ENVFILE" ]]; then echo "proxy is not running" >&2; exit 1; fi
# shellcheck disable=SC1090
source "$ENVFILE"
LEVEL="${1:-0x4000}"
MS="${2:-1500}"
exec /var/home/fred/Projects/Torque/spike/ffkick2 "$VIRT_EVENT" "$LEVEL" "$MS"
