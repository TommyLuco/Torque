"""App-level preferences for Torque.

These are the panel's own settings: how often it polls, whether it starts the
bridge by itself, how many events it keeps. Wheel forces live in the tuning
file (torque-tune.conf) and are deliberately not duplicated here.
"""

from __future__ import annotations

import json
import os
from pathlib import Path

SETTINGS_PATH = Path.home() / ".config" / "torque" / "gui.json"

DEFAULTS: dict[str, object] = {
    "refresh_ms": 1000,
    "auto_start_bridge": True,
    "events_kept": 12,
    "always_show_steam_strip": False,
    "confirm_destructive": True,
}

REFRESH_CHOICES = (500, 1000, 2000, 5000)
EVENTS_MIN, EVENTS_MAX = 5, 50


def normalise(raw: dict) -> dict:
    """One value per known key, with anything unusable replaced by the default.

    A hand-edited or half-written file must never take the window down, so every
    value is checked for type and range here and again on save.
    """
    values = dict(DEFAULTS)
    refresh = raw.get("refresh_ms")
    if isinstance(refresh, int) and refresh in REFRESH_CHOICES:
        values["refresh_ms"] = refresh
    for key in ("auto_start_bridge", "always_show_steam_strip", "confirm_destructive"):
        if isinstance(raw.get(key), bool):
            values[key] = raw[key]
    kept = raw.get("events_kept")
    if isinstance(kept, int) and not isinstance(kept, bool):
        values["events_kept"] = max(EVENTS_MIN, min(EVENTS_MAX, kept))
    return values


def read_settings(path: Path = SETTINGS_PATH) -> dict:
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return dict(DEFAULTS)
    if not isinstance(raw, dict):
        return dict(DEFAULTS)
    return normalise(raw)


def write_settings(values: dict, path: Path = SETTINGS_PATH) -> None:
    """Write atomically; raises OSError when the location is not writable."""
    path.parent.mkdir(parents=True, exist_ok=True)
    temp = path.with_name(path.name + ".tmp")
    temp.write_text(
        json.dumps(normalise(values), indent=2) + "\n", encoding="utf-8"
    )
    os.replace(temp, path)
