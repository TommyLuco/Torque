#!/usr/bin/env python3
"""Show how much each tuning lever moves the force the bridge sends.

Every setting is swept across its configured range while the rest stay at the
values in spike/torque-tune.conf. A row is a prediction from the same scalar
formulas the daemons run: shape_mag()/shape_level()/speed_gain()/apply_dc() in
uinput-ff-proxy.c, and the auto-center, kerb/surface, impact, slide, spin and
traction maths in torque-auto.c. The probe column says which situation the row
assumes, so a row is not mistaken for a universal measurement.

"flat" means two slider positions produce the identical force: the setting has
a dead part of its range. "NO EFFECT" means it has no effect at all on the
probed channel.

The RUNNING BRIDGE section reads /tmp/torque-uinput.log and
/tmp/torque-auto.log: it shows the values the daemons actually loaded, which
effect types are really arriving, and warns when the file and the running
bridge disagree (a stale bridge or an unsignalled reload). It also warns when
a running daemon predates the binary on disk, which is what a rebuild without
a bridge restart looks like.

No game and no wheel movement are needed:

    ./spike/torque-tune-check.py
    ./spike/torque-tune-check.py --speed 0     # standstill torque
    ./spike/torque-tune-check.py --strict      # exit 1 if a lever has no effect
"""

from __future__ import annotations

import argparse
import math
import os
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from torque_gui.tuning import (  # noqa: E402
    RANGES,
    TUNING_GROUP,
    TUNING_SPECS,
    read_config,
)

LOG_PROXY = Path("/tmp/torque-uinput.log")
LOG_SIDECAR = Path("/tmp/torque-auto.log")
SPEED = 100.0

LABELS = {key: label for key, label, _step in TUNING_SPECS}
LABELS["INVERT"] = "Invert Torque"
GROUPS = dict(TUNING_GROUP)
GROUPS["INVERT"] = "MASTER"


def clamp(value: float, low: float, high: float) -> float:
    return low if value < low else high if value > high else value


# ---- uinput-ff-proxy.c -----------------------------------------------------
def speed_gain(kmh: float) -> float:
    if kmh < 0.0:
        return 1.0
    if kmh <= 15.0:
        return 0.55
    if kmh <= 120.0:
        return 0.55 + (kmh - 15.0) / (120.0 - 15.0) * (1.0 - 0.55)
    if kmh <= 220.0:
        return 1.0 + (kmh - 120.0) / (220.0 - 120.0) * 0.40
    return 1.40


def shape_mag(a: float, cfg: dict[str, float]) -> float:
    gamma = cfg["GAMMA"]
    if gamma > 0.0 and gamma != 1.0:
        a = a**gamma
    minforce = cfg["MINFORCE"]
    if minforce > 0.0:
        a *= 1.0 + minforce * (1.0 - a) * (1.0 - a)
    boost = cfg["BOOST"]
    if boost > 0.0 and boost != 1.0:
        a *= boost
    knee = cfg["KNEE"]
    if knee < 0.999 and a > knee:
        t = (a - knee) / (1.0 - knee)
        a = knee + (1.0 - knee) * (t / (1.0 + t))
    return min(a, 1.0)


def constant_level(level: float, cfg: dict[str, float], speed: float = SPEED) -> int:
    """Steady-state level after DC removal, shaping and speed compensation."""
    v = clamp(level / 32767.0, -1.0, 1.0)
    if abs(v) < 0.0005:
        return int(level)
    # apply_dc() settles with the follower sitting on the target, so the
    # steady component is scaled by (1 - DC).
    v *= 1.0 - clamp(cfg["DC"], 0.0, 1.0)
    sign = -1.0 if v < 0.0 else 1.0
    a = min(shape_mag(abs(v), cfg) * speed_gain(speed), 1.0)
    return int(round(sign * a * 32767.0))


# ---- torque-auto.c ------------------------------------------------------------
def autocenter_level(pos: float, vel: float, cfg: dict[str, float]) -> int:
    idle = 0.008
    ac = clamp(cfg["AUTOCENTER"], 0.0, 1.0)
    apos = abs(pos)
    torque = 0.0
    if apos > idle:
        a = min(1.0, (apos - idle) / (0.75 - idle))
        mag = ac * a**0.4
        limit = max(0.45 * ac, mag)
        mag = min(mag, limit)  # no standing-still boost while moving
        mag = max(mag, 0.12 * ac)  # the floor scales with the slider
        torque = -mag if pos > 0.0 else mag
    torque -= (0.25 + clamp(cfg["DAMPER"], 0.0, 1.0) * 1.5) * vel * 0.9
    torque = clamp(torque, -1.0, 1.0)
    return int(abs(torque) * 32000.0)


def kerb_level(vert: float, surface: int, cfg: dict[str, float], speed: float = SPEED) -> int:
    k = clamp(cfg["KERB"], 0.0, 4.0)
    if k <= 0.0 or speed <= cfg["KERB_SPEED"] or surface not in (5, 6):
        return 0
    rough = 0.0
    if vert > cfg["KERB_THRESH"]:
        rough = clamp(
            (vert - cfg["KERB_THRESH"]) / max(cfg["KERB_SPAN"], 0.1), 0.0, 1.0
        )
    target = max(rough, clamp(cfg["KERB_FLOOR"], 0.0, 1.0))
    return min(int((cfg["KERB_BASE"] + target * cfg["KERB_AMP"]) * k), 32767)


def offtrack_level(surface: int, cfg: dict[str, float], speed: float = SPEED) -> int:
    k = clamp(cfg["KERB"], 0.0, 4.0)
    if k <= 0.0 or speed <= cfg["KERB_SPEED"] or not 2 <= surface <= 4:
        return 0
    own = cfg["GRASS"] if surface <= 3 else cfg["GRAVEL"]
    return min(
        int((cfg["KERB_BASE"] + cfg["KERB_AMP"]) * k * cfg["SURFACE"] * own),
        32767,
    )


def impact_level(mag: float, drop: float, cfg: dict[str, float]) -> int:
    level = 6000 + int((mag - 20.0) * 180.0) + int(drop * 700.0)
    level = int(clamp(level, 6000, 20000))
    return int(level * clamp(cfg["IMPACT"], 0.0, 3.0))


def slide_level(slip: float, cfg: dict[str, float]) -> int:
    amount = clamp((slip - cfg["SLIP_THRESH"]) / max(cfg["SLIP_SPAN"], 0.1), 0.0, 1.0)
    return min(int((400 + amount * 9000.0) * clamp(cfg["SLIP"], 0.0, 3.0)), 14000)


def spin_level(lon: float, cfg: dict[str, float]) -> int:
    amount = clamp((lon - cfg["SPIN_THRESH"]) / 5.0, 0.0, 1.0)
    return min(int((400 + amount * 9000.0) * clamp(cfg["SPIN"], 0.0, 3.0)), 14000)


def tyre_weight_level(
    cfg: dict[str, float], pos: float = 0.5, peak: float = 20.0, speed: float = 33.3
) -> int:
    """Weight the sidecar adds while grip is missing, at a given lock.

    ``peak`` is the car's recent cornering torque in Nm and ``speed`` the
    speed in m/s; a car and a speed are what makes the row a real number.
    """
    idle = 0.008
    tyre = clamp(cfg["TYRE_WEIGHT"], 0.0, 1.5)
    lf = clamp((abs(pos) - idle) / (0.75 - idle), 0.0, 1.0)
    haven = 0.55 + 0.45 * min(peak / 20.0, 1.0)
    sf = clamp(speed / 25.0, 0.0, 1.0)
    if speed > 33.0:
        sf *= 1.0 - min((speed - 33.0) / 30.0, 0.40)
    weight = tyre * haven * sf * (0.45 + 0.35 * lf)
    knee = clamp(cfg["TYRE_KNEE"], 0.05, 0.94)
    if abs(pos) > knee:
        over = min(1.0, (abs(pos) - knee) / (0.95 - knee))
        weight += tyre * haven * 0.55 * over
    return int(min(weight, 1.0) * 32000.0)


# key, probe, metric(cfg), kind
ROWS = [
    ("INVERT", "game torque sign", lambda c: 1 if c["INVERT"] >= 0.5 else 0, "binary"),
    ("GAIN", "device gain", lambda c: int(c["GAIN"] * 32767.0), "level"),
    ("DC", "constant 61%", lambda c: constant_level(20000, c), "level"),
    (
        "SLEW",
        "time to full scale",
        lambda c: int(32767.0 / c["SLEW"] * 1000.0) if c["SLEW"] > 0 else 54,
        "ms",
    ),
    ("MINFORCE", "constant 9%", lambda c: constant_level(3000, c), "level"),
    ("GAMMA", "constant 37%", lambda c: constant_level(12000, c), "level"),
    ("BOOST", "constant 49%", lambda c: constant_level(16000, c), "level"),
    ("KNEE", "constant 92%", lambda c: constant_level(30000, c), "level"),
    (
        "RELEASE",
        "texture decay time",
        lambda c: c["RELEASE"] if c["RELEASE"] > 20 else 120.0,
        "ms",
    ),
    ("AUTOCENTER", "half lock, still", lambda c: autocenter_level(0.5, 0.0, c), "level"),
    (
        "DAMPER",
        "half lock, moving",
        lambda c: int(min((0.25 + c["DAMPER"] * 1.5) * 2.0 * 0.9, 1.0) * 32000.0),
        "level",
    ),
    ("TYRE_WEIGHT", "grip loss, half lock", lambda c: tyre_weight_level(c, 0.5), "level"),
    ("TYRE_KNEE", "grip loss, 80% lock", lambda c: tyre_weight_level(c, 0.8), "level"),
    ("TYRE_RELEASE", "weight return time", lambda c: c["TYRE_RELEASE"], "ms"),
    ("KERB", "rumble strip, vert 20", lambda c: kerb_level(20, 6, c), "level"),
    ("KERB_THRESH", "rumble strip, vert 20", lambda c: kerb_level(20, 6, c), "level"),
    ("KERB_SPAN", "rumble strip, vert 20", lambda c: kerb_level(20, 6, c), "level"),
    ("KERB_FREQ", "texture period", lambda c: c["KERB_FREQ"], "ms"),
    (
        "KERB_SPEED",
        "moves at 100 km/h",
        lambda c: 1 if 100.0 > c["KERB_SPEED"] else 0,
        "binary",
    ),
    ("KERB_FLOOR", "strip below threshold", lambda c: kerb_level(3, 6, c), "level"),
    ("KERB_BASE", "rumble strip, vert 20", lambda c: kerb_level(20, 6, c), "level"),
    ("KERB_AMP", "rumble strip, vert 20", lambda c: kerb_level(20, 6, c), "level"),
    ("SURFACE", "gravel at 100 km/h", lambda c: offtrack_level(4, c), "level"),
    ("GRASS", "grass at 100 km/h", lambda c: offtrack_level(3, c), "level"),
    ("GRAVEL", "gravel at 100 km/h", lambda c: offtrack_level(4, c), "level"),
    ("SURFACE_FREQ", "texture period", lambda c: c["SURFACE_FREQ"], "ms"),
    ("IMPACT", "40 m/s², 2 m/s drop", lambda c: impact_level(40, 2, c), "level"),
    (
        "IMPACT_THRESH",
        "trigger at 25 m/s²",
        lambda c: 1 if 25.0 > c["IMPACT_THRESH"] else 0,
        "binary",
    ),
    (
        "IMPACT_DROP",
        "trigger at 5 m/s drop",
        lambda c: 1 if 5.0 > c["IMPACT_DROP"] else 0,
        "binary",
    ),
    ("IMPACT_MS", "impact length", lambda c: c["IMPACT_MS"], "ms"),
    ("IMPACT_COOL", "cooldown", lambda c: c["IMPACT_COOL"], "ms"),
    ("SLIP", "slide, 5° slip", lambda c: slide_level(5, c), "level"),
    ("SLIP_THRESH", "slide, 5° slip", lambda c: slide_level(5, c), "level"),
    ("SLIP_SPAN", "slide, 5° slip", lambda c: slide_level(5, c), "level"),
    ("SLIP_FREQ", "texture period", lambda c: c["SLIP_FREQ"], "ms"),
    ("SPIN", "spin, lon 6", lambda c: spin_level(6, c), "level"),
    ("SPIN_THRESH", "spin, lon 6", lambda c: spin_level(6, c), "level"),
    ("SPIN_FREQ", "texture period", lambda c: c["SPIN_FREQ"], "ms"),
    ("TRACTION", "pull, tmag 8000", lambda c: min(int(8000 * c["TRACTION"]), 14000), "level"),
]


def fmt(value: float) -> str:
    return f"{int(round(value))}" if abs(value - round(value)) < 1e-9 else f"{value:.2f}"


def sweep(key: str, metric, cfg: dict[str, float]):
    low, high = RANGES[key]
    points = [low + (high - low) * i / 20.0 for i in range(21)]
    values = []
    for point in points:
        probe = dict(cfg)
        probe[key] = point
        values.append(metric(probe))
    return points, values


def verdict(kind: str, points, values) -> str:
    if kind == "binary":
        for i in range(1, len(values)):
            if values[i] != values[i - 1]:
                return f"switch {fmt(points[i - 1])}→{fmt(points[i])}"
        return "stuck " + ("on" if values[0] else "off")

    if all(values[i] == values[0] for i in range(len(values))):
        return "NO EFFECT"
    # A flat run needs at least two consecutive samples; a single endpoint is
    # not a dead part of the range.
    prefix = 1
    while prefix < len(values) and values[prefix] == values[0]:
        prefix += 1
    suffix = 1
    while suffix < len(values) and values[-1 - suffix] == values[-1]:
        suffix += 1
    flat = []
    if prefix > 1:
        flat.append(f"flat ≤{fmt(points[prefix - 1])}")
    if suffix > 1:
        flat.append(f"flat ≥{fmt(points[len(values) - suffix])}")
    return "works" if not flat else "partial: " + ", ".join(flat)


def last_matching(path: Path, prefix: str) -> str | None:
    try:
        data = path.read_bytes()[-262144:]
    except OSError:
        return None
    for line in reversed(data.decode("utf-8", "replace").splitlines()):
        if line.startswith(prefix):
            return line
    return None


def first_matching(path: Path, prefix: str, limit: int = 8192) -> str | None:
    """The daemons log their startup tuning once, at the top of the log."""
    try:
        data = path.read_bytes()[:limit]
    except OSError:
        return None
    for line in data.decode("utf-8", "replace").splitlines():
        if line.startswith(prefix):
            return line
    return None


def running_pids(comm: str) -> list[int]:
    pids = []
    try:
        entries = list(Path("/proc").iterdir())
    except OSError:
        return pids
    for entry in entries:
        if not entry.name.isdigit():
            continue
        try:
            if (entry / "comm").read_text().strip() == comm:
                pids.append(int(entry.name))
        except OSError:
            continue
    return sorted(pids)


def process_start_epoch(pid: int) -> float | None:
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
        ticks = float(stat.rsplit(")", 1)[1].split()[19])
        for line in Path("/proc/stat").read_text().splitlines():
            if line.startswith("btime "):
                return float(line.split()[1]) + ticks / os.sysconf("SC_CLK_TCK")
    except (OSError, ValueError, IndexError):
        return None
    return None


def main() -> int:
    global SPEED
    parser = argparse.ArgumentParser(
        description="Predict each tuning lever's effect and compare with the running bridge."
    )
    parser.add_argument("--config", type=Path, default=None, help="tuning file to read")
    parser.add_argument(
        "--speed",
        type=float,
        default=SPEED,
        help="speed in km/h used for the game-torque and texture probes (default 100)",
    )
    parser.add_argument(
        "--strict", action="store_true", help="exit 1 when a lever has no effect"
    )
    args = parser.parse_args()
    SPEED = args.speed
    cfg = read_config(args.config) if args.config else read_config()

    print("Torque TUNE IMPACT — one setting swept, everything else at the file value")
    print(f"speed probe {SPEED:g} km/h; no game or wheel movement needed\n")

    broken = []
    group = None
    header = (
        f"  {'setting':<18}{'value':>7}  {'range':<12}{'probe':<24}"
        f"{'output':<16}verdict"
    )
    for key, probe, metric, kind in ROWS:
        section = GROUPS.get(key, "MASTER")
        if section != group:
            if group is not None:
                print()
            print(section)
            print(header)
            group = section
        points, values = sweep(key, metric, cfg)
        result = verdict(kind, points, values)
        if result.startswith(("NO EFFECT", "stuck")):
            broken.append(key)
        low, high = RANGES[key]
        output = "on/off" if kind == "binary" else f"{fmt(min(values))} → {fmt(max(values))}"
        if kind == "ms":
            output += " ms"
        print(
            f"  {LABELS.get(key, key):<18}{cfg[key]:>7.2f}  "
            f"{fmt(low) + '..' + fmt(high):<12}{probe:<24}{output:<16}{result}"
        )

    print("\nRUNNING BRIDGE")
    proxy = last_matching(LOG_PROXY, "tuning:") or first_matching(LOG_PROXY, "tuning:")
    stats = last_matching(LOG_PROXY, "stats:")
    sidecar = last_matching(LOG_SIDECAR, "auto: steer=")

    if proxy:
        print(f"  proxy   {proxy.strip()}")
        match = re.search(
            r"invert=(\d+).*?slew=([\d.]+).*?dc=([\d.]+).*?minforce=([\d.]+)"
            r".*?gamma=([\d.]+).*?boost=([\d.]+).*?knee=([\d.]+)",
            proxy,
        )
        if match:
            loaded = {
                "INVERT": float(match.group(1)),
                "SLEW": float(match.group(2)),
                "DC": float(match.group(3)),
                "MINFORCE": float(match.group(4)),
                "GAMMA": float(match.group(5)),
                "BOOST": float(match.group(6)),
                "KNEE": float(match.group(7)),
            }
            stale = [k for k, v in loaded.items() if abs(v - cfg[k]) > 0.02]
            if stale:
                print(
                    "  ! file and running proxy differ for "
                    + ", ".join(stale)
                    + " — apply live or restart the bridge"
                )
    else:
        print(f"  proxy   no tuning line in {LOG_PROXY}")

    if stats:
        types = re.search(
            r"types=const:(\d+) per:(\d+) cond:(\d+) oth:(\d+)", stats
        )
        effects = re.search(r"effects=(\d+)", stats)
        if types:
            const, per, cond, oth = (int(g) for g in types.groups())
            print(
                f"  traffic constant={const} periodic={per} "
                f"condition={cond} other={oth}"
                + (f" effects={effects.group(1)}" if effects else "")
            )
            if cond == 0:
                print("  ! no condition effects arrive: spring/damper modes are inert")
            if per == 0 and oth == 0:
                print("  ! no periodic/ramp effects arrive: texture-only levers cannot be felt")
    else:
        print(f"  proxy   no stats line in {LOG_PROXY}")

    if sidecar:
        gain = re.search(r"gain=([\d.]+)", sidecar)
        print(f"  sidecar {sidecar.strip()}")
        if gain and abs(float(gain.group(1)) - cfg["GAIN"]) > 0.02:
            print(
                f"  ! sidecar gain={gain.group(1)} differs from GAIN="
                f"{cfg['GAIN']:.2f} — apply live or restart the bridge"
            )
    else:
        print(f"  sidecar no status line in {LOG_SIDECAR}")

    for label, comm, binary in (
        ("proxy", "uinput-ff-proxy", HERE / "uinput-ff-proxy"),
        ("sidecar", "torque-auto", HERE / "torque-auto"),
    ):
        try:
            built = binary.stat().st_mtime
        except OSError:
            continue
        for pid in running_pids(comm):
            started = process_start_epoch(pid)
            if started is not None and started + 1.0 < built:
                print(
                    f"  ! {label} pid {pid} started before {binary.name} was "
                    "rebuilt — restart the bridge to run the current code"
                )

    print(
        "\nA row is the predicted force for its probe. 'flat' means part of the "
        "range makes no difference."
    )
    if broken:
        print("No-effect levers: " + ", ".join(broken))
    if args.strict and broken:
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
