"""System helpers for Torque: paths, processes, logs and Steam setup.

Nothing here touches Qt, so it can be imported by tests and other tools.
"""

from __future__ import annotations

import os
import re
import shutil
import time
from collections import deque
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
SPIKE = ROOT / "spike"
# In-tree tuning file, kept as the fallback for a machine with no profile yet.
# A normal run uses the materialised profile tuning below.
CONFIG = SPIKE / "torque-tune.conf"
CONFIG_DIR = Path.home() / ".config" / "torque"
RUNTIME_TUNE = CONFIG_DIR / "tune.conf"
PROFILE_DIR = CONFIG_DIR / "profiles"
PROFILE_ACTIVE = CONFIG_DIR / "active.json"
WHEELS_SCRIPT = SPIKE / "torque-wheels.py"
ENTRY_SCRIPT = SPIKE / "torque-gui.py"
SESSION_SCRIPT = SPIKE / "torque-session.sh"
SIDECAR_SCRIPT = SPIKE / "torque-sidecar.sh"
ENSURE_SCRIPT = SPIKE / "torque-ensure.sh"
STOP_SCRIPT = SPIKE / "torque-stop-all.sh"
RESTART_SCRIPT = SPIKE / "torque-restart.sh"
TEST_SCRIPT = SPIKE / "test-force.sh"
STEAM_SETUP_SCRIPT = SPIKE / "torque-steam-setup.py"
STEAM_LAUNCH_OPTION = f"{SPIKE / 'lmu-run.sh'} %command%"
SESSION_LOG = Path("/tmp/torque-session.log")
RESTART_LOG = Path("/tmp/torque-restart.log")
PROXY_LOG = Path("/tmp/torque-uinput.log")
SIDECAR_LOG = Path("/tmp/torque-auto.log")
SESSION_ENV = Path("/tmp/torque-uinput.env")
TELEM_SNAPSHOT = Path("/tmp/torque-telem")
BASH = shutil.which("bash") or "/bin/bash"
STEAM_APP_ID = "2399420"

GAME_COMM = "Le Mans Ultima"
PROXY_COMM = "uinput-ff-proxy"
SIDECAR_COMM = "torque-auto"
PROXY_BIN = SPIKE / "uinput-ff-proxy"
SIDECAR_BIN = SPIKE / "torque-auto"


def scan_procs() -> dict[str, list[int]]:
    """One pass over /proc: process name -> sorted pids.

    The refresh loop needs three process names every second. Scanning once and
    looking names up in the result avoids opening every /proc/<pid>/comm three
    or four times per tick.
    """
    found: dict[str, list[int]] = {}
    try:
        entries = os.scandir("/proc")
    except OSError:
        return found
    with entries:
        for entry in entries:
            if not entry.name.isdigit():
                continue
            try:
                with open(f"/proc/{entry.name}/comm", "rb") as handle:
                    comm = handle.read().decode("utf-8", "replace").strip()
            except (OSError, ValueError):
                continue
            if comm:
                found.setdefault(comm, []).append(int(entry.name))
    for pids in found.values():
        pids.sort()
    return found


def pids_of(procs: dict[str, list[int]], comm: str, prefix: bool = False) -> list[int]:
    """Look up a process name in a scan_procs() snapshot."""
    if not prefix:
        return list(procs.get(comm, ()))
    pids: list[int] = []
    for name, found in procs.items():
        if name.startswith(comm):
            pids.extend(found)
    return sorted(pids)


def pids_for(comm: str, prefix: bool = False) -> list[int]:
    """Live scan; use for user actions, not for the one-second refresh."""
    return pids_of(scan_procs(), comm, prefix)


def process_start_time(pid: int) -> float | None:
    """Wall-clock start of a process, or None when /proc does not answer."""
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
        # comm can contain spaces and parentheses, so split after the last ')'.
        ticks = float(stat.rsplit(")", 1)[1].split()[19])
        for line in Path("/proc/stat").read_text().splitlines():
            if line.startswith("btime "):
                return float(line.split()[1]) + ticks / os.sysconf("SC_CLK_TCK")
    except (OSError, ValueError, IndexError):
        return None
    return None


def started_from_current_build(pid: int, binary: Path) -> bool:
    """True when the process was started from the binary now on disk.

    A daemon built before live reload existed has no SIGHUP handler, and the
    default action for SIGHUP is termination, so the GUI only signals a process
    that started after its executable was replaced.
    """
    started = process_start_time(pid)
    try:
        built = binary.stat().st_mtime
    except OSError:
        return False
    if started is None:
        return False
    return built <= started + 1.0


def catches_sighup(pid: int) -> bool:
    """True when the process installed a SIGHUP handler.

    ``started_from_current_build`` compares file times, so rebuilding a daemon
    makes live tuning look unsignallable until the bridge is restarted, even
    though the running process does handle the reload: the tuning file is
    written and no signal ever reaches the daemons. The kernel knows which
    signals a process catches, so ask it directly. A process that does not
    catch SIGHUP must never be signalled, because the default action is
    termination and that would drop the virtual wheel mid-game.
    """
    try:
        status = Path(f"/proc/{pid}/status").read_text(encoding="utf-8")
    except OSError:
        return False
    for line in status.splitlines():
        if not line.startswith("SigCgt:"):
            continue
        try:
            caught = int(line.split(":", 1)[1].strip(), 16)
        except ValueError:
            return False
        # SIGHUP is signal 1, the lowest bit of the caught-signal mask.
        return bool(caught & 0x1)
    return False


def read_env_file(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    try:
        text = path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return values
    for line in text.splitlines():
        if "=" not in line:
            continue
        key, value = line.split("=", 1)
        values[key.strip()] = value.strip().strip('"')
    return values


def config_path() -> Path:
    """The tuning file the daemons are running from right now.

    A profile materialises its values into the runtime file; the in-tree file
    is only used before the first profile has been written.
    """
    override = os.environ.get("TORQUE_TUNE", "").strip()
    if override:
        return Path(override)
    return RUNTIME_TUNE if RUNTIME_TUNE.exists() else CONFIG


def physical_event() -> Path:
    """The wheel node the running bridge was started on.

    The bridge records it in the session file, so the panel follows whatever
    wheel the profile resolved instead of a node compiled into the app.
    """
    node = read_env_file(SESSION_ENV).get("PHYS_EVENT", "").strip()
    return Path(node) if node else Path("/dev/input/event3")


class LogTail:
    """Incremental tail of a log file, keeping the last ``limit`` lines.

    Reading the whole file every tick was cheap only while the logs were small:
    the proxy writes an upload line for every Torque update. This keeps a byte
    offset and only reads what was appended, and restarts cleanly when the file
    is replaced or truncated.
    """

    _RESET_TAIL = 128 * 1024

    def __init__(self, path: Path, limit: int = 600):
        self.path = path
        self.limit = limit
        self.lines: deque[str] = deque(maxlen=limit)
        self._offset = 0
        self._inode: int | None = None
        self._partial = b""
        self._missing = True

    def read(self) -> list[str]:
        try:
            stat = self.path.stat()
        except OSError:
            self.lines.clear()
            self._offset = 0
            self._inode = None
            self._partial = b""
            self._missing = True
            return list(self.lines)
        if self._missing or self._inode != stat.st_ino or stat.st_size < self._offset:
            self._reset(stat)
        if stat.st_size > self._offset:
            try:
                with self.path.open("rb") as handle:
                    handle.seek(self._offset)
                    chunk = handle.read(self._RESET_TAIL)
            except OSError:
                return list(self.lines)
            self._offset += len(chunk)
            self._append(chunk)
        return list(self.lines)

    def _reset(self, stat: os.stat_result) -> None:
        self._missing = False
        self._inode = stat.st_ino
        self._offset = 0
        self._partial = b""
        self.lines.clear()
        if stat.st_size == 0:
            return
        try:
            with self.path.open("rb") as handle:
                skipped = max(0, stat.st_size - self._RESET_TAIL)
                if skipped:
                    handle.seek(skipped)
                data = handle.read()
        except OSError:
            return
        # Advance by what was actually read: the file can grow between stat()
        # and read(), and using st_size would replay those bytes next poll.
        self._offset = skipped + len(data)
        if skipped:
            # The seek can land mid-line; that fragment is not useful.
            data = data.split(b"\n", 1)[-1]
        self._append(data)

    def _append(self, chunk: bytes) -> None:
        parts = (self._partial + chunk).split(b"\n")
        self._partial = parts.pop()
        for raw in parts:
            self.lines.append(raw.decode("utf-8", "replace"))
        if len(self._partial) > 8192:
            self._partial = b""


_SNAPSHOT_RE = re.compile(
    r"FFBT\s+(\d+)\s+t=\s*([0-9.]+)\s+speed=\s*([0-9.]+)"
    r"\s+accel=\s*([0-9.]+)\s+steer=\s*(-?\d+)\s+valid=([01])"
)


def read_telemetry_snapshot(path: Path = TELEM_SNAPSHOT) -> dict | None:
    """Newest sample the sidecar published, or None when it published none.

    The sidecar writes this fixed-width line several times a second; its
    two-second status log is far too coarse to drive the live panel. ``t`` is
    CLOCK_MONOTONIC seconds -- the same clock as time.monotonic() -- so the
    caller can age the sample without trusting file times.
    """
    try:
        text = path.read_text(encoding="ascii", errors="replace")
    except OSError:
        return None
    match = _SNAPSHOT_RE.search(text)
    if match is None:
        return None
    seq, stamp, speed, accel, steer, valid = match.groups()
    return {
        "seq": int(seq),
        "t": float(stamp),
        "speed": float(speed),
        "accel": float(accel),
        "steer_raw": int(steer),
        "valid": valid == "1",
    }


def steam_launch_configured() -> bool:
    """Check whether Steam has the wrapper launch option for LMU."""
    roots = [Path.home() / ".local/share/Steam", Path.home() / ".steam/steam"]
    seen: set[Path] = set()
    for root in roots:
        try:
            users = list((root / "userdata").iterdir())
        except OSError:
            continue
        for user in users:
            path = user / "config" / "localconfig.vdf"
            try:
                resolved = path.resolve()
                if resolved in seen or not path.is_file():
                    continue
                seen.add(resolved)
                text = path.read_text(encoding="utf-8", errors="replace")
            except OSError:
                continue
            marker = f'"{STEAM_APP_ID}"'
            start = text.find(marker)
            if start < 0:
                continue
            brace = text.find("{", start)
            if brace < 0:
                continue
            depth = 0
            in_quote = False
            escaped = False
            end = len(text)
            for index in range(brace, len(text)):
                char = text[index]
                if in_quote:
                    if escaped:
                        escaped = False
                    elif char == "\\":
                        escaped = True
                    elif char == '"':
                        in_quote = False
                else:
                    if char == '"':
                        in_quote = True
                    elif char == "{":
                        depth += 1
                    elif char == "}":
                        depth -= 1
                        if depth == 0:
                            end = index + 1
                            break
            block = text[start:end]
            match = re.search(
                r'"LaunchOptions"[ \t]+"([^"]*lmu-run\.sh[^"]*)"', block
            )
            if match:
                return True
    return False
