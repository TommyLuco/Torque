"""Wheel profiles: everything that changes from one wheel to another.

A profile is the whole per-wheel contract:

* ``match``    - which device it belongs to (vendor, product, name, driver)
* ``virtual``  - what the game should see (name, and optional VID/PID)
* ``backend``  - how the correction layer must behave for that wheel's driver
* ``game``     - per-game bits (LMU's wheel profile name prefix)
* ``tune``     - the force settings the daemons read

The daemons never read this file. When the bridge starts, the active profile is
materialised into a flat ``tune.conf`` plus a handful of ``TORQUE_*`` variables,
so the C side and the shell scripts keep working from the same small interface
they already had. That is what makes a new wheel a profile instead of a patch.
"""

from __future__ import annotations

import json
import os
import re
import shlex
from pathlib import Path

from . import tuning
from .system import CONFIG_DIR, SPIKE
from .system import PROFILE_ACTIVE as ACTIVE_PATH
from .system import PROFILE_DIR, RUNTIME_TUNE

VERSION = 1
LEGACY_TUNE = SPIKE / "torque-tune.conf"

# Constants only render reliably everywhere, so this is the safe default for
# any wheel whose driver we cannot identify.
BACKEND_CONSTANT = {
    "periodic": "synthetic",
    "conditions": "synthetic",
    "autocenter": "software",
    "gain": "bridge",
    "ac_sign": -1,
    "invert": True,
    "speed_comp": True,
}

# A driver that renders periodic and condition effects itself (hid-universal-
# pidff, hid-tmff2, hid-fanatecff, hid-logitech-hidpp) needs no synthesised
# textures and no software spring: it needs the game's effects passed through.
BACKEND_NATIVE = {
    "periodic": "native",
    "conditions": "native",
    "autocenter": "hardware",
    "gain": "driver",
    "ac_sign": 1,
    "invert": False,
    "speed_comp": False,
}

# Drivers that render the standard effect set themselves.
NATIVE_DRIVERS = ("pidff", "tmff", "fanatecff", "hidpp", "simagic", "ffbeast")


def _legacy_tune() -> dict[str, float]:
    """The tuning this machine is already happy with, when there is one."""
    if not LEGACY_TUNE.exists():
        return dict(tuning.DEFAULTS)
    return tuning.read_config(LEGACY_TUNE)


def _preset_g29() -> dict:
    return {
        "version": VERSION,
        "name": "Logitech G29",
        "note": (
            "Constant-force bridge for Logitech wheels on the kernel driver. "
            "That driver draws only constant effects, so the bridge supplies "
            "the textures and the auto-center itself."
        ),
        "match": {
            "vendor": "046d",
            "product": "c24f",
            "name": "Logitech G29",
            "driver_contains": ["logitech"],
        },
        "virtual": {"name": "Logitech G29", "vendor": "", "product": ""},
        "backend": dict(BACKEND_CONSTANT),
        "game": {"device_prefix": "Logitech G29", "lmu": True},
        "tune": _legacy_tune(),
    }


def _preset_native() -> dict:
    tune = dict(tuning.DEFAULTS)
    # No shaping and no software centering: the driver and the game own both.
    tune.update(
        {
            "INVERT": 0.0,
            "AUTOCENTER": 0.0,
            "DAMPER": 0.0,
            "BOOST": 1.0,
            "MINFORCE": 0.0,
            "KNEE": 1.0,
            "GAMMA": 1.0,
        }
    )
    return {
        "version": VERSION,
        "name": "Wheel with native force feedback",
        "note": (
            "For wheels whose kernel driver renders periodic and condition "
            "effects itself (hid-universal-pidff, hid-tmff2, hid-fanatecff, "
            "hid-logitech-hidpp). Effects pass through untouched and the "
            "auto-center sidecar is not started."
        ),
        "match": {"driver_contains": list(NATIVE_DRIVERS)},
        "virtual": {"name": "", "vendor": "", "product": ""},
        "backend": dict(BACKEND_NATIVE),
        "game": {"device_prefix": "", "lmu": True},
        "tune": tune,
    }


def _preset_generic() -> dict:
    tune = dict(tuning.DEFAULTS)
    tune.update({"MINFORCE": 0.15, "BOOST": 1.20, "AUTOCENTER": 0.20})
    return {
        "version": VERSION,
        "name": "Generic wheel",
        "note": (
            "Fallback for any force-feedback device that matches another "
            "profile. Uses the constant-force path, which every FF driver "
            "renders, and the device keeps its own name so games see it."
        ),
        "match": {},
        "virtual": {"name": "", "vendor": "", "product": ""},
        "backend": dict(BACKEND_CONSTANT),
        "game": {"device_prefix": "", "lmu": True},
        "tune": tune,
    }


PRESETS = {
    "g29": _preset_g29,
    "native": _preset_native,
    "generic": _preset_generic,
}


# --------------------------------------------------------------- file store
def slugify(name: str) -> str:
    slug = re.sub(r"[^a-z0-9]+", "-", name.strip().lower()).strip("-")
    return slug or "profile"


def ensure_presets() -> None:
    """Write the shipped presets once; never touch a user's edited copy."""
    try:
        PROFILE_DIR.mkdir(parents=True, exist_ok=True)
    except OSError:
        return
    for slug, factory in PRESETS.items():
        path = PROFILE_DIR / f"{slug}.json"
        if path.exists():
            continue
        try:
            _write_file(path, factory())
        except OSError:
            continue


def _read_file(path: Path) -> dict | None:
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    if not isinstance(raw, dict):
        return None
    return _normalise(raw)


def _write_file(path: Path, profile: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temp = path.with_name(path.name + ".tmp")
    temp.write_text(
        json.dumps(_normalise(profile), indent=2) + "\n", encoding="utf-8"
    )
    os.replace(temp, path)


def _normalise(profile: dict) -> dict:
    """One shape for every profile, whatever a hand edit left behind."""
    match = profile.get("match") if isinstance(profile.get("match"), dict) else {}
    virtual = (
        profile.get("virtual") if isinstance(profile.get("virtual"), dict) else {}
    )
    backend = (
        profile.get("backend") if isinstance(profile.get("backend"), dict) else {}
    )
    game = profile.get("game") if isinstance(profile.get("game"), dict) else {}
    merged_backend = dict(BACKEND_CONSTANT)
    merged_backend.update(backend)
    if merged_backend.get("periodic") not in ("synthetic", "native"):
        merged_backend["periodic"] = "synthetic"
    if merged_backend.get("conditions") not in ("synthetic", "native"):
        merged_backend["conditions"] = "synthetic"
    if merged_backend.get("autocenter") not in ("software", "hardware", "off"):
        merged_backend["autocenter"] = "software"
    if merged_backend.get("gain") not in ("bridge", "driver"):
        merged_backend["gain"] = "bridge"
    try:
        merged_backend["ac_sign"] = -1 if float(merged_backend["ac_sign"]) < 0 else 1
    except (KeyError, TypeError, ValueError):
        merged_backend["ac_sign"] = -1
    tune = profile.get("tune") if isinstance(profile.get("tune"), dict) else {}
    values = dict(tuning.DEFAULTS)
    for key in tuning.DEFAULTS:
        if key not in tune:
            continue
        try:
            values[key] = tuning.clamp(key, float(tune[key]))
        except (TypeError, ValueError):
            continue
    contains = match.get("driver_contains")
    if isinstance(contains, str):
        contains = [contains]
    if not isinstance(contains, list):
        contains = []
    return {
        "version": VERSION,
        "name": str(profile.get("name") or "Unnamed wheel"),
        "note": str(profile.get("note") or ""),
        "match": {
            "vendor": str(match.get("vendor") or "").lower(),
            "product": str(match.get("product") or "").lower(),
            "name": str(match.get("name") or ""),
            "driver_contains": [str(item).lower() for item in contains if item],
        },
        "virtual": {
            "name": str(virtual.get("name") or ""),
            "vendor": str(virtual.get("vendor") or "").lower(),
            "product": str(virtual.get("product") or "").lower(),
        },
        "backend": {
            **merged_backend,
            "invert": bool(merged_backend.get("invert", True)),
        },
        "game": {
            "device_prefix": str(game.get("device_prefix") or ""),
            "lmu": bool(game.get("lmu", True)),
        },
        "tune": values,
    }


def list_slugs() -> list[str]:
    ensure_presets()
    try:
        paths = sorted(PROFILE_DIR.glob("*.json"))
    except OSError:
        return []
    return [path.stem for path in paths]


def load(slug: str) -> dict | None:
    return _read_file(PROFILE_DIR / f"{slug}.json")


def all_profiles() -> list[tuple[str, dict]]:
    profiles: list[tuple[str, dict]] = []
    for slug in list_slugs():
        profile = load(slug)
        if profile is not None:
            profiles.append((slug, profile))
    return profiles


def save(profile: dict, slug: str | None = None) -> str:
    slug = slug or slugify(profile.get("name", "profile"))
    _write_file(PROFILE_DIR / f"{slug}.json", profile)
    return slug


def import_file(path) -> str | None:
    """Copy a profile file into the store and return its slug.

    A shared or hand-written profile is just a JSON file, so loading one is a
    file dialog and a copy into the store; nothing is overwritten, and a name
    clash gets a suffix instead.
    """
    try:
        raw = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    if not isinstance(raw, dict):
        return None
    profile = _normalise(raw)
    slug = _unique_slug(slugify(profile["name"]))
    _write_file(PROFILE_DIR / f"{slug}.json", profile)
    return slug


def export_file(profile: dict, path) -> Path:
    """Write a profile out as a file the user can move or share.

    The file is exactly what import_file() reads back, so a profile can be
    carried between machines without touching the config directory.
    """
    target = Path(path)
    if target.suffix.lower() != ".json":
        target = target.with_suffix(".json")
    _write_file(target, profile)
    return target


def _unique_slug(base: str) -> str:
    """A file name no profile is using yet."""
    slug = base
    counter = 2
    while (PROFILE_DIR / f"{slug}.json").exists():
        slug = f"{base}-{counter}"
        counter += 1
    return slug


def clone(slug: str, name: str) -> str:
    """Copy a profile under a new name, keeping its match and backend.

    A new profile never lands on top of an existing one, shipped presets
    included: a name already on disk gets a suffix. Overwriting is only ever
    done by save_active_tune(), which rewrites the profile it resolved.
    """
    source = load(slug) or _preset_generic()
    profile = json.loads(json.dumps(source))
    profile["name"] = name.strip() or "New wheel"
    profile["note"] = f"Copy of {source.get('name', slug)}."
    new_slug = _unique_slug(slugify(profile["name"]))
    _write_file(PROFILE_DIR / f"{new_slug}.json", profile)
    return new_slug


# ------------------------------------------------------------------- active
def active_slug() -> str | None:
    try:
        raw = json.loads(ACTIVE_PATH.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    slug = raw.get("profile") if isinstance(raw, dict) else None
    return str(slug) if slug else None


def set_active(slug: str | None) -> None:
    """Pin a profile, or pass None to let detection choose every launch."""
    CONFIG_DIR.mkdir(parents=True, exist_ok=True)
    temp = ACTIVE_PATH.with_name(ACTIVE_PATH.name + ".tmp")
    temp.write_text(
        json.dumps({"profile": slug}) + "\n", encoding="utf-8"
    )
    os.replace(temp, ACTIVE_PATH)


# --------------------------------------------------------------- selection
def score(match: dict, wheel) -> int:
    """How specifically this profile claims the given wheel."""
    if wheel is None or not match:
        return 0
    points = 0
    vendor = (match.get("vendor") or "").lower()
    product = (match.get("product") or "").lower()
    if product and product == wheel.product:
        points += 100
        if vendor and vendor == wheel.vendor:
            points += 40
    elif vendor and vendor == wheel.vendor:
        points += 10
    name = (match.get("name") or "").lower()
    if name and wheel.name.lower().startswith(name):
        points += 30
    driver = (wheel.driver or "").lower()
    if driver:
        for wanted in match.get("driver_contains") or []:
            if wanted and wanted in driver:
                points += 50
                break
    return points


def resolve(wheel=None) -> tuple[str, dict]:
    """The profile in force for this wheel: pinned, best match, then generic."""
    profiles = all_profiles()
    if not profiles:
        ensure_presets()
        profiles = all_profiles()
    pinned = active_slug()
    if pinned:
        for slug, profile in profiles:
            if slug == pinned:
                return slug, profile
    best_slug = ""
    best_profile = None
    best_score = -1
    for slug, profile in profiles:
        points = score(profile.get("match") or {}, wheel)
        if points > best_score:
            best_slug, best_profile, best_score = slug, profile, points
    if best_profile is None:
        generic = load("generic") or _preset_generic()
        return "generic", generic
    return best_slug, best_profile


# ------------------------------------------------------------- materialise
def materialise(profile: dict) -> Path:
    """Write the profile's tuning where the daemons read it."""
    tuning.write_config(
        {**tuning.DEFAULTS, **(profile.get("tune") or {})}, RUNTIME_TUNE
    )
    return RUNTIME_TUNE


def save_active_tune(values: dict[str, float], slug: str | None = None) -> str:
    """Store tuning edits in the active profile and publish them live.

    The caller passes the slug it resolved for the attached wheel: resolving
    again without one would pick a different profile on a machine where the
    match depends on the device.
    """
    slug = slug or resolve()[0]
    profile = load(slug) or _preset_generic()
    profile["tune"] = {**tuning.DEFAULTS, **values}
    save(profile, slug)
    materialise(profile)
    return slug


def shell_env(profile: dict, wheel, slug: str) -> list[str]:
    """The launcher's environment: device paths, identity and backend flags."""
    tune_path = materialise(profile)
    backend = profile["backend"]
    virtual = profile["virtual"]
    game = profile["game"]
    needs_sidecar = (
        backend["periodic"] == "synthetic" or backend["autocenter"] == "software"
    )
    mode = "constant" if backend["autocenter"] == "software" else "off"
    hardware_autocenter = backend["autocenter"] == "hardware"
    virt_name = virtual["name"] or (wheel.name if wheel else "")
    values = {
        "PROFILE": profile["name"],
        "PROFILE_SLUG": slug,
        "TUNE": str(tune_path),
        "PHYS_EVENT": wheel.event if wheel else "",
        "PHYS_JS": wheel.js if wheel else "",
        "PHYS_HIDRAW": wheel.hidraw if wheel else "",
        "PHYS_NAME": wheel.name if wheel else "",
        "WHEEL_VENDOR": wheel.vendor if wheel else "",
        "WHEEL_PRODUCT": wheel.product if wheel else "",
        "WHEEL_DRIVER": wheel.driver if wheel else "",
        "VIRT_NAME": virt_name,
        "VIRT_VENDOR": virtual["vendor"],
        "VIRT_PRODUCT": virtual["product"],
        "SIDECAR": "1" if needs_sidecar else "0",
        "AUTOCENTER_MODE": mode,
        "TEXTURES": "1" if backend["periodic"] == "synthetic" else "0",
        "AC_SIGN": str(int(backend["ac_sign"])),
        "GAIN_OWNER": backend["gain"],
        "HARDWARE_AUTOCENTER": "1" if hardware_autocenter else "0",
        "GAME_DEVICE_PREFIX": game["device_prefix"] or virt_name,
        "GAME_LMU": "1" if game.get("lmu", True) else "0",
        "LMU_SETUP": "1" if game.get("lmu", True) else "0",
        "SPEED_COMP": "1" if backend.get("speed_comp", True) else "0",
    }
    return [f"{key}={shlex.quote(str(value))}" for key, value in values.items()]


def describe(profile: dict, wheel) -> str:
    """Two lines a user can act on: what was found, and how it will be driven."""
    backend = profile["backend"]
    if wheel is not None:
        detected = (
            f"Detected: {wheel.name} ({wheel.id}), "
            f"driver {wheel.driver or 'unknown'}"
        )
    else:
        detected = "Detected: no force-feedback device"
    effects = (
        "the driver renders effects itself"
        if backend["periodic"] == "native"
        else "the bridge generates textures as constants"
    )
    if backend["autocenter"] == "software":
        centering = "bridge centering"
    elif backend["autocenter"] == "hardware":
        centering = "wheel centering"
    else:
        centering = "no centering"
    direction = "direction mirrored" if backend["invert"] else "direction as-is"
    gain = "bridge gain" if backend["gain"] == "bridge" else "game gain"
    return detected + "\n" + "  ·  ".join(
        (effects, centering, direction, gain)
    ) + "."
