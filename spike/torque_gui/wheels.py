"""Find the force-feedback wheels attached to this machine.

Nothing here knows about a particular wheel. Every FF wheel shows up as an
evdev node whose ``capabilities/ff`` is non-empty; the rest - which event node,
which hidraw node, which joystick node, which kernel driver, what the steering
range is - is read from sysfs and from the device itself.

The one trap worth spelling out: the bridge's own virtual wheel looks exactly
like the real one (same name, VID and PID, because that is what games bind
their bindings to). It is excluded by its sysfs path: real wheels live under
``/devices/pci...`` or ``/devices/platform...``, uinput devices live under
``/devices/virtual/input``.
"""

from __future__ import annotations

import fcntl
import os
import re
import struct
from dataclasses import dataclass, field
from pathlib import Path

DEVICES_FILE = Path("/proc/bus/input/devices")
SYS_INPUT = Path("/sys/class/input")
SYS_HIDRAW = Path("/sys/class/hidraw")

# linux/input-event-codes.h
ABS_X = 0x00
FF_RUMBLE = 0x50
FF_PERIODIC = 0x51
FF_CONSTANT = 0x52
FF_SPRING = 0x53
FF_DAMPER = 0x55
FF_RAMP = 0x57


def _eviocgabs(code: int) -> int:
    """_IOR('E', 0x40 + code, struct input_absinfo) - 6 x s32."""
    return 0x80000000 | (24 << 16) | (ord("E") << 8) | (0x40 + code)


def _abs_value(path: Path, code: int) -> tuple[int, int] | None:
    """(min, max) of one axis, or None when it cannot be read."""
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_CLOEXEC)
    except OSError:
        return None
    try:
        buf = bytearray(24)
        fcntl.ioctl(fd, _eviocgabs(code), buf)
        _value, minimum, maximum, _fuzz, _flat, _res = struct.unpack(
            "6i", bytes(buf)
        )
        return minimum, maximum
    except OSError:
        return None
    finally:
        os.close(fd)


def _bits(text: str) -> set[int]:
    """Decode a sysfs capabilities word list into bit numbers."""
    found: set[int] = set()
    for index, word in enumerate(text.split()):
        try:
            value = int(word, 16)
        except ValueError:
            continue
        for bit in range(64):
            if value >> bit & 1:
                found.add(index * 64 + bit)
    return found


def _sysfs_text(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8", errors="replace").strip()
    except OSError:
        return ""


@dataclass
class Wheel:
    """One physical force-feedback device."""

    event: str
    name: str
    vendor: str
    product: str
    phys: str = ""
    driver: str = ""
    hidraw: str = ""
    js: str = ""
    ff_bits: set[int] = field(default_factory=set)
    abs_x: tuple[int, int] | None = None

    @property
    def id(self) -> str:
        return f"{self.vendor}:{self.product}"

    @property
    def native_conditions(self) -> bool:
        """True when the device advertises condition effects at all."""
        return bool(self.ff_bits & {FF_SPRING, FF_DAMPER})

    def label(self) -> str:
        bits = [self.name or self.event, self.id]
        if self.driver:
            bits.append(self.driver)
        return "  ·  ".join(bits)

    def as_dict(self) -> dict:
        return {
            "event": self.event,
            "name": self.name,
            "vendor": self.vendor,
            "product": self.product,
            "phys": self.phys,
            "driver": self.driver,
            "hidraw": self.hidraw,
            "js": self.js,
            "abs_x": list(self.abs_x) if self.abs_x else None,
            "label": self.label(),
        }


def _read_blocks() -> list[dict[str, str]]:
    """Parse /proc/bus/input/devices into one dict per input device."""
    try:
        text = DEVICES_FILE.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return []
    blocks: list[dict[str, str]] = []
    for raw in text.split("\n\n"):
        info: dict[str, str] = {}
        for line in raw.splitlines():
            if len(line) < 2 or line[1] != ":":
                continue
            # "H: Handlers=event3 js0" -> keep the part after the first '=',
            # otherwise the prefix of the first entry hides the node names.
            _key, _sep, rest = line[2:].strip().partition("=")
            info[line[0]] = rest.strip()
        if not info.get("N"):
            continue
        name = info["N"].strip()
        if name.startswith('"') and name.endswith('"'):
            name = name[1:-1]
        info["name"] = name
        blocks.append(info)
    return blocks


def _event_node(block: dict[str, str]) -> str:
    for handler in (block.get("H") or "").split():
        if re.fullmatch(r"event\d+", handler):
            return f"/dev/input/{handler}"
    return ""


def _js_node(block: dict[str, str]) -> str:
    for handler in (block.get("H") or "").split():
        if re.fullmatch(r"js\d+", handler):
            return f"/dev/input/{handler}"
    return ""


def _is_virtual(block: dict[str, str]) -> bool:
    sysfs = block.get("S") or ""
    if sysfs.startswith("/devices/virtual"):
        return True
    # A wheel we invented is the only FF device here without a bus path.
    return not (block.get("P") or "").strip()


def _driver_name(event: str) -> str:
    """The kernel driver bound to the HID device behind this event node.

    The event node's parent is the input device; the input device's parent is
    the HID device that owns the driver (``logitech``, ``hid-universal-pidff``,
    ``hid-tmff2`` ...). That name is the only per-device hint the kernel gives
    about how effects will be rendered.
    """
    for candidate in (
        SYS_INPUT / event / "device" / "device" / "driver",
        SYS_INPUT / event / "device" / "driver",
    ):
        try:
            target = candidate.resolve(strict=True)
        except OSError:
            continue
        return target.name
    return ""


def _hidraw_map() -> list[dict[str, str]]:
    """Every hidraw node with its HID identity and physical path."""
    found: list[dict[str, str]] = []
    try:
        nodes = list(SYS_HIDRAW.iterdir())
    except OSError:
        return found
    for node in nodes:
        uevent = {}
        try:
            text = (node / "device" / "uevent").read_text(
                encoding="utf-8", errors="replace"
            )
        except OSError:
            continue
        for line in text.splitlines():
            key, _, value = line.partition("=")
            uevent[key.strip()] = value.strip()
        found.append(
            {
                "node": f"/dev/{node.name}",
                "hid_id": uevent.get("HID_ID", ""),
                "phys": uevent.get("HID_PHYS", ""),
                "name": uevent.get("HID_NAME", ""),
                "driver": uevent.get("DRIVER", ""),
            }
        )
    return found


def _hidraw_for(hidraws: list[dict[str, str]], vendor: str, product: str,
                phys: str) -> str:
    """The hidraw node of the wheel itself, not of the mouse next to it."""
    for entry in hidraws:
        if phys and entry["phys"] == phys:
            return entry["node"]
    for entry in hidraws:
        parts = entry["hid_id"].split(":")
        if len(parts) != 3:
            continue
        try:
            bus, hid_vendor, hid_product = (int(part, 16) for part in parts)
        except ValueError:
            continue
        if bus != 3:
            continue
        if f"{hid_vendor:04x}" == vendor and f"{hid_product:04x}" == product:
            return entry["node"]
    return ""


def detect() -> list[Wheel]:
    """Every physical force-feedback device, wheel-like first."""
    blocks = _read_blocks()
    hidraws = _hidraw_map()
    groups: dict[str, list[dict[str, str]]] = {}
    for block in blocks:
        key = (block.get("P") or "").strip() or f"@{block.get('S', '')}"
        groups.setdefault(key, []).append(block)

    wheels: list[Wheel] = []
    for _key, group in groups.items():
        for block in group:
            event = _event_node(block)
            if not event:
                continue
            if _is_virtual(block):
                continue
            capabilities = SYS_INPUT / Path(event).name / "device" / "capabilities"
            ff_bits = _bits(_sysfs_text(capabilities / "ff"))
            if not ff_bits:
                continue
            identity = block.get("I") or ""
            vendor = product = ""
            match = re.search(r"Vendor=([0-9a-fA-F]+)", identity)
            if match:
                vendor = f"{int(match.group(1), 16):04x}"
            match = re.search(r"Product=([0-9a-fA-F]+)", identity)
            if match:
                product = f"{int(match.group(1), 16):04x}"
            js = ""
            for sibling in group:
                js = js or _js_node(sibling)
            wheels.append(
                Wheel(
                    event=event,
                    name=block.get("name") or event,
                    vendor=vendor,
                    product=product,
                    phys=(block.get("P") or "").strip(),
                    driver=_driver_name(Path(event).name),
                    hidraw=_hidraw_for(
                        hidraws, vendor, product, (block.get("P") or "").strip()
                    ),
                    js=js,
                    ff_bits=ff_bits,
                    abs_x=_abs_value(Path(event), ABS_X),
                )
            )

    # A wheel has a steering axis; anything else with FF (a rumble pad) is
    # kept but sorted last so the obvious choice comes first.
    wheels.sort(key=lambda w: (w.abs_x is None, w.event))
    return wheels


def steering_range(event: str) -> tuple[int, int] | None:
    """ABS_X range of one event node, for scaling the steering readout."""
    return _abs_value(Path(event), ABS_X)


def find(event: str) -> Wheel | None:
    for wheel in detect():
        if wheel.event == event:
            return wheel
    return None


def preferred(candidates: list[Wheel] | None = None) -> Wheel | None:
    """The wheel to use when the user has not chosen one.

    ``TORQUE_PHYS_EVENT`` wins (the bridge is already running on that node),
    then the first device that has a steering axis.
    """
    wheels = candidates if candidates is not None else detect()
    if not wheels:
        return None
    wanted = os.environ.get("TORQUE_PHYS_EVENT", "").strip()
    if wanted:
        for wheel in wheels:
            if wheel.event == wanted:
                return wheel
    for wheel in wheels:
        if wheel.abs_x is not None:
            return wheel
    return wheels[0]
