"""Tuning model for Torque.

The GUI sliders, the shared torque-tune.conf file and the daemons all describe the
same settings. This module is the single place that knows their names, ranges,
display units and config representation.
"""

from __future__ import annotations

import os
import re
from pathlib import Path

from .system import config_path

DEFAULTS = {
    # The G29 needs the bridge to mirror LMU's torque, and write_config()
    # materialises every default into torque-tune.conf. A 0 here silently turned
    # the direction off the first time the GUI saved a file that had no INVERT
    # key, so it now matches the "Invert Torque: On" default the window uses.
    "INVERT": 1.00,
    "GAIN": 1.00,
    "DC": 0.00,
    "SLEW": 60000.0,
    "MINFORCE": 0.30,
    "GAMMA": 1.00,
    "BOOST": 1.50,
    "KNEE": 0.72,
    "RELEASE": 120.0,
    "AUTOCENTER": 0.24,
    "DAMPER": 0.10,
    "KERB": 1.50,
    "KERB_THRESH": 5.0,
    "KERB_SPAN": 10.0,
    "KERB_FREQ": 70.0,
    "KERB_SPEED": 8.0,
    "SURFACE": 1.60,
    "GRASS": 1.35,
    "GRAVEL": 1.20,
    "SURFACE_FREQ": 90.0,
    "KERB_FLOOR": 0.50,
    "KERB_BASE": 1500.0,
    "KERB_AMP": 20000.0,
    "IMPACT": 1.00,
    "IMPACT_THRESH": 18.0,
    "IMPACT_DROP": 1.5,
    "IMPACT_MS": 180.0,
    "IMPACT_COOL": 500.0,
    "SLIP": 1.50,
    "SLIP_THRESH": 0.9,
    "SLIP_SPAN": 3.5,
    "SLIP_FREQ": 70.0,
    "SPIN": 1.50,
    "SPIN_THRESH": 0.6,
    "SPIN_FREQ": 110.0,
    "TRACTION": 0.85,
    "TYRE_WEIGHT": 0.50,
    # Where the tyre stops being able to use more lock, and how slowly the
    # weight added during grip loss is allowed to come back out again.
    "TYRE_KNEE": 0.55,
    "TYRE_RELEASE": 250.0,
}

RANGES = {
    "INVERT": (0.0, 1.0),
    "GAIN": (0.0, 1.0),
    "DC": (0.0, 0.5),
    "SLEW": (0.0, 60000.0),
    "MINFORCE": (0.0, 0.9),
    "GAMMA": (0.4, 3.0),
    "BOOST": (0.5, 4.0),
    "KNEE": (0.2, 1.0),
    "RELEASE": (0.0, 500.0),
    "AUTOCENTER": (0.0, 1.0),
    "DAMPER": (0.0, 1.0),
    "KERB": (0.0, 2.0),
    "KERB_THRESH": (2.0, 40.0),
    "KERB_SPAN": (4.0, 40.0),
    "KERB_FREQ": (10.0, 120.0),
    "KERB_SPEED": (0.0, 120.0),
    "SURFACE": (0.0, 4.0),
    "GRASS": (0.0, 4.0),
    "GRAVEL": (0.0, 4.0),
    "SURFACE_FREQ": (5.0, 150.0),
    "KERB_FLOOR": (0.0, 1.0),
    "KERB_BASE": (0.0, 3000.0),
    "KERB_AMP": (0.0, 20000.0),
    "IMPACT": (0.0, 1.5),
    "IMPACT_THRESH": (5.0, 120.0),
    "IMPACT_DROP": (0.0, 10.0),
    "IMPACT_MS": (40.0, 600.0),
    "IMPACT_COOL": (100.0, 2000.0),
    "SLIP": (0.0, 1.5),
    "SLIP_THRESH": (0.5, 20.0),
    "SLIP_SPAN": (1.0, 30.0),
    "SLIP_FREQ": (10.0, 120.0),
    "SPIN": (0.0, 1.5),
    "SPIN_THRESH": (0.2, 10.0),
    "SPIN_FREQ": (10.0, 120.0),
    "TRACTION": (0.0, 1.5),
    "TYRE_WEIGHT": (0.0, 1.5),
    "TYRE_KNEE": (0.2, 0.94),
    "TYRE_RELEASE": (50.0, 2000.0),
}

# key, label, slider step. Ranges come from RANGES and SLIDER_DIVISOR so a
# setting is described in exactly one place. The *_FREQ keys are historical
# names: the daemons read them as periods in milliseconds, and the labels and
# units say so.
TUNING_SPECS = [
    ("GAIN", "Overall gain", 1),
    ("DC", "DC removal", 1),
    ("SLEW", "Slew limit", 500),
    ("MINFORCE", "Low-force lift", 1),
    ("GAMMA", "Force gamma", 1),
    ("BOOST", "Force boost", 1),
    ("KNEE", "Soft knee", 1),
    ("RELEASE", "Effect release", 10),
    ("AUTOCENTER", "Auto-center", 1),
    ("DAMPER", "Damper", 1),
    ("KERB", "Kerb strength", 1),
    ("KERB_THRESH", "Kerb threshold", 1),
    ("KERB_SPAN", "Kerb span", 1),
    ("KERB_FREQ", "Kerb period", 1),
    ("KERB_SPEED", "Kerb min speed", 1),
    ("KERB_FLOOR", "Kerb floor", 1),
    ("KERB_BASE", "Kerb base level", 50),
    ("KERB_AMP", "Kerb peak level", 100),
    ("SURFACE", "Off-track master", 1),
    ("GRASS", "Grass / dirt", 1),
    ("GRAVEL", "Gravel", 1),
    ("SURFACE_FREQ", "Off-track period", 1),
    ("IMPACT", "Impact strength", 1),
    ("IMPACT_THRESH", "Impact threshold", 1),
    ("IMPACT_DROP", "Impact speed drop", 1),
    ("IMPACT_MS", "Impact length", 10),
    ("IMPACT_COOL", "Impact cooldown", 50),
    ("SLIP", "Slide strength", 1),
    ("SLIP_THRESH", "Slide threshold", 1),
    ("SLIP_SPAN", "Slide span", 5),
    ("SLIP_FREQ", "Slide period", 1),
    ("SPIN", "Spin strength", 1),
    ("SPIN_THRESH", "Spin threshold", 1),
    ("SPIN_FREQ", "Spin period", 1),
    ("TRACTION", "Traction kick", 1),
    ("TYRE_WEIGHT", "Tyre weight", 1),
    ("TYRE_KNEE", "Tyre lock knee", 1),
    ("TYRE_RELEASE", "Tyre weight release", 10),
]

TUNING_GROUP = {
    "GAIN": "MASTER",
    "DC": "MASTER",
    "SLEW": "MASTER",
    "MINFORCE": "MASTER",
    "GAMMA": "MASTER",
    "BOOST": "MASTER",
    "KNEE": "MASTER",
    "RELEASE": "MASTER",
    "AUTOCENTER": "AUTO-CENTER",
    "DAMPER": "AUTO-CENTER",
    "KERB": "KERB / RUMBLE",
    "KERB_THRESH": "KERB / RUMBLE",
    "KERB_SPAN": "KERB / RUMBLE",
    "KERB_FREQ": "KERB / RUMBLE",
    "KERB_SPEED": "KERB / RUMBLE",
    "KERB_FLOOR": "KERB / RUMBLE",
    "KERB_BASE": "KERB / RUMBLE",
    "KERB_AMP": "KERB / RUMBLE",
    "SURFACE": "KERB / RUMBLE",
    "GRASS": "KERB / RUMBLE",
    "GRAVEL": "KERB / RUMBLE",
    "SURFACE_FREQ": "KERB / RUMBLE",
    "IMPACT": "IMPACT",
    "IMPACT_THRESH": "IMPACT",
    "IMPACT_DROP": "IMPACT",
    "IMPACT_MS": "IMPACT",
    "IMPACT_COOL": "IMPACT",
    "SLIP": "SLIDE / SPIN",
    "SLIP_THRESH": "SLIDE / SPIN",
    "SLIP_SPAN": "SLIDE / SPIN",
    "SLIP_FREQ": "SLIDE / SPIN",
    "SPIN": "SLIDE / SPIN",
    "SPIN_THRESH": "SLIDE / SPIN",
    "SPIN_FREQ": "SLIDE / SPIN",
    "TRACTION": "SLIDE / SPIN",
    "TYRE_WEIGHT": "AUTO-CENTER",
    "TYRE_KNEE": "AUTO-CENTER",
    "TYRE_RELEASE": "AUTO-CENTER",
}

# Slider units per config unit. Default 100 means the config value is a 0..1
# ratio shown as a percentage.
SLIDER_DIVISOR = {
    "SLEW": 1,
    "KERB_THRESH": 1,
    "KERB_SPAN": 1,
    "KERB_FREQ": 1,
    "KERB_SPEED": 1,
    "IMPACT_THRESH": 1,
    "IMPACT_MS": 1,
    "IMPACT_COOL": 1,
    "SLIP_FREQ": 1,
    "SPIN_FREQ": 1,
    "SURFACE_FREQ": 1,
    "RELEASE": 1,
    "KERB_BASE": 1,
    "KERB_AMP": 1,
    "TYRE_RELEASE": 1,
    "IMPACT_DROP": 10,
    "SLIP_THRESH": 10,
    "SLIP_SPAN": 10,
    "SPIN_THRESH": 10,
}

UNIT_OF = {
    "SLEW": "u/s",
    "KERB_THRESH": "m/s²",
    "KERB_SPAN": "m/s²",
    "KERB_FREQ": "ms",
    "KERB_SPEED": "km/h",
    "IMPACT_THRESH": "m/s²",
    "IMPACT_DROP": "km/h",
    "IMPACT_MS": "ms",
    "IMPACT_COOL": "ms",
    "SLIP_THRESH": "°",
    "SLIP_SPAN": "°",
    "SLIP_FREQ": "ms",
    "SPIN_FREQ": "ms",
    "SURFACE_FREQ": "ms",
    "RELEASE": "ms",
    "TYRE_RELEASE": "ms",
}


def slider_bounds(key: str) -> tuple[int, int]:
    divisor = SLIDER_DIVISOR.get(key, 100)
    low, high = RANGES[key]
    return int(round(low * divisor)), int(round(high * divisor))


def clamp(key: str, value: float) -> float:
    low, high = RANGES[key]
    return max(low, min(high, value))


def read_config(path=None) -> dict[str, float]:
    path = Path(path) if path else config_path()
    values = dict(DEFAULTS)
    try:
        text = path.read_text(encoding="utf-8")
    except OSError:
        return values
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line or "=" not in line:
            continue
        key, value = line.split("=", 1)
        key = key.strip().upper()
        if key not in values:
            continue
        try:
            values[key] = clamp(key, float(value.strip()))
        except ValueError:
            continue
    return values


def write_config(values: dict[str, float], path=None) -> None:
    path = Path(path) if path else config_path()
    lines = [
        "# Torque tuning. Shared by torque-gui.py, torque-session.sh and torque-sidecar.sh.",
        "# Values are normalized unless noted.",
        "# MINFORCE is a low-force lift (zero in stays zero), not a floor.",
        "# *_FREQ keys are periods in milliseconds; IMPACT_DROP is a speed drop in m/s.",
    ]
    for key in DEFAULTS:
        lines.append(f"{key}={values[key]:.3f}")
    temp = path.with_name(path.name + ".tmp")
    temp.write_text("\n".join(lines) + "\n", encoding="utf-8")
    os.replace(temp, path)


def slider_to_config(key: str, value: int) -> float:
    return value / SLIDER_DIVISOR.get(key, 100)


def config_to_slider(key: str, value: float) -> int:
    return int(round(value * SLIDER_DIVISOR.get(key, 100)))


def format_slider_input(key: str, value: int) -> str:
    """The bare number to prefill when editing a slot, without its unit."""
    if key == "SLEW":
        return f"{int(value)}"
    divisor = SLIDER_DIVISOR.get(key, 100)
    if key in ("GAMMA", "SURFACE", "BOOST", "KNEE", "GRASS", "GRAVEL"):
        return f"{value / 100:.2f}"
    if key == "IMPACT_DROP":
        return f"{slider_to_config(key, value) * 3.6:.1f}"
    if divisor == 1:
        return f"{int(value)}"
    if divisor == 10:
        return f"{value / 10:.1f}"
    return f"{int(value)}"


def parse_slider_text(key: str, text: str) -> int | None:
    """Turn typed text back into a slider value, or None when it is not a number.

    The typed number is the quantity the panel shows - percent, a × factor, or a
    unit-suffixed value such as ``5 m/s²`` or ``6k u/s`` - so a user can retype
    what they read instead of converting it.
    """
    cleaned = text.strip().lower().replace("\u00d7", " ").replace(",", ".")
    if key == "SLEW" and cleaned in ("off", "none"):
        return 0
    match = re.match(r"^([+-]?\d*\.?\d+)", cleaned)
    if not match:
        return None
    try:
        number = float(match.group(1))
    except ValueError:
        return None
    # "6k u/s" means 6000, but the k in "7.2 km/h" is part of the unit.
    rest = cleaned[match.end():].lstrip()
    if rest.startswith("k") and not rest.startswith("km"):
        number *= 1000.0
    divisor = SLIDER_DIVISOR.get(key, 100)
    if key in ("GAMMA", "SURFACE", "BOOST", "KNEE", "GRASS", "GRAVEL"):
        return int(round(number * 100))
    if key == "IMPACT_DROP":
        # Shown in km/h; the slider counts 0.1 m/s.
        return int(round(number / 3.6 * 10))
    if divisor == 1:
        return int(round(number))
    if divisor == 10:
        return int(round(number * 10))
    return int(round(number))


def format_slider_value(key: str, value: int) -> str:
    divisor = SLIDER_DIVISOR.get(key, 100)
    unit = UNIT_OF.get(key, "")
    if key == "SLEW":
        if value <= 0:
            return "Off"
        if value >= 1000:
            return f"{value / 1000:g}k u/s"
        return f"{value} u/s"
    if key in (
        "GAMMA",
        "SURFACE",
        "BOOST",
        "KNEE",
        "GRASS",
        "GRAVEL",
    ):
        return f"{value / 100:.2f}×"
    if divisor == 1:
        return f"{int(value)} {unit}".strip()
    if key == "IMPACT_DROP":
        # The daemon compares a speed drop in m/s, which is the config unit;
        # the panel shows the same threshold converted to km/h.
        return f"{slider_to_config(key, value) * 3.6:.1f} km/h"
    if divisor == 10:
        return f"{value / 10:.1f} {unit}".strip()
    return f"{value}%"
