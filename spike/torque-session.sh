#!/usr/bin/env bash
# Cold-start the game with the Torque bridge attached.
# Do not run this while the game or the proxy is already running.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
cd "$HERE/.."
# shellcheck source=torque-lib.sh
source "$HERE/torque-lib.sh"

if torque_proc_running 'Le Mans Ultima' 1 || torque_proc_running uinput-ff-proxy || torque_proc_running torque-auto; then
  echo "The game, the Torque proxy, or the auto-center sidecar is already running; stop them first." >&2
  exit 1
fi

# Wheel and profile first: the game-side profile is keyed to the name the game
# will see, which the profile owns, not this script.
if ! RESOLVED="$(python3 "$HERE/torque-wheels.py" --env)"; then
  echo "Torque: could not resolve a wheel and profile" >&2
  exit 1
fi
while IFS= read -r line; do
  if [[ -z "$line" ]]; then
    continue
  fi
  eval "export $line"
done <<<"$RESOLVED"

python3 - "$LMU_SETUP" "$GAME_DEVICE_PREFIX" <<'PY'
"""Point LMU's own wheel profile at the wheel the bridge presents.

LMU keys its device entries by DirectInput name, so the entry to edit is the
one the profile makes the game see. Inversion and vendor effects move to the
bridge, and the vibrotactile level is raised because LMU ships it at zero and
the bridge can only shape effects that exist.
"""
import json
import shutil
import sys
import time
from pathlib import Path

setup, prefix = sys.argv[1], sys.argv[2]
if setup != "1":
    print("game profile: left alone (profile does not configure LMU)")
    raise SystemExit(0)
if not prefix:
    print("game profile: no device prefix in profile; left alone")
    raise SystemExit(0)

player = None
for root in (Path.home() / ".local/share/Steam", Path.home() / ".steam/steam"):
    candidate = root / "steamapps/common/Le Mans Ultimate/UserData/player"
    if candidate.is_dir():
        player = candidate
        break
if player is None:
    print("game profile: LMU user data not found; left alone")
    raise SystemExit(0)

config = player / "direct input.json"
controls = player / "current controls.json"
stamp = time.strftime("%Y%m%d-%H%M%S")
for path in (config, controls):
    if path.exists():
        shutil.copy2(path, path.with_name(path.name + ".torque-backup-" + stamp))

changed = 0
if config.exists():
    data = json.loads(config.read_text(encoding="utf-8"))
    for name, entry in data.get("Devices", {}).items():
        feedback = entry.get("Force Feedback")
        if not name.lower().startswith(prefix.lower()):
            continue
        if not isinstance(feedback, dict):
            continue
        feedback["Invert Force Feedback"] = False
        # TrueForce/vendor effects bypass the emulated wheel's standard path.
        feedback["Use vendor specific Force Feedback"] = False
        # A constant effect is signed, so the bridge can shape and flip it.
        feedback["constant steering force"] = True
        feedback["Vibrotactile effects strength"] = 8000.0
        changed += 1
    config.write_text(json.dumps(data, indent=1), encoding="utf-8")
if controls.exists():
    data = json.loads(controls.read_text(encoding="utf-8"))
    data.setdefault("Force Feedback", {})["Steering torque filter"] = 8.0
    controls.write_text(json.dumps(data, indent=1), encoding="utf-8")
print(f"game profile: {changed} wheel profile(s) updated for '{prefix}'")
PY

./spike/torque-ensure.sh

sleep 0.2

exec ./spike/lmu-play.sh
