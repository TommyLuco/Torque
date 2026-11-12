#!/usr/bin/env bash
set -euo pipefail
STEAM="${STEAM:-/var/home/fred/.local/share/Steam}"
APPID=2399420
export STEAM_COMPAT_DATA_PATH="$STEAM/steamapps/compatdata/$APPID"
export STEAM_COMPAT_CLIENT_INSTALL_PATH="$STEAM"
export STEAM_COMPAT_APP_ID="$APPID"
export SteamAppId="$APPID"
export SteamGameId="$APPID"
PROTON="$STEAM/compatibilitytools.d/GE-Proton11-12/proton"
RUNTIME="$STEAM/steamapps/common/SteamLinuxRuntime_4/_v2-entry-point"
GAME="$STEAM/steamapps/common/Le Mans Ultimate/start_protected_game.exe"
WRAP="$STEAM/ubuntu12_32/steam-launch-wrapper"
REAPER="$STEAM/ubuntu12_32/reaper"
for f in "$PROTON" "$RUNTIME" "$GAME" "$WRAP" "$REAPER"; do
  [[ -x "$f" ]] || { echo "missing/not executable: $f" >&2; exit 1; }
done
exec "$WRAP" -- "$REAPER" SteamLaunch AppId="$APPID" -- \
  "$RUNTIME" --verb=waitforexitandrun -- \
  /var/home/fred/Projects/Torque/spike/lmu-run.sh \
  "$PROTON" waitforexitandrun "$GAME"
