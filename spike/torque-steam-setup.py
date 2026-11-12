#!/usr/bin/env python3
"""Install the Torque launch option for Le Mans Ultimate in Steam.

Steam rewrites localconfig.vdf when it exits, so the launch option must be
written while Steam is closed.  This helper can close Steam cleanly, write the
option with a backup, and start Steam again.

It only installs the wrapper; it never starts Torque.
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

APP_ID = "2399420"
OPTION = f"{Path(__file__).resolve().parent / 'lmu-run.sh'} %command%"
GAME_COMM = "Le Mans Ultima"


def pids_for(comm: str, prefix: bool = False) -> list[int]:
    found: list[int] = []
    proc = Path("/proc")
    try:
        entries = list(proc.iterdir())
    except OSError:
        return found
    for entry in entries:
        if not entry.name.isdigit():
            continue
        try:
            name = (entry / "comm").read_text().strip()
        except (OSError, UnicodeDecodeError):
            continue
        if name.startswith(comm) if prefix else name == comm:
            found.append(int(entry.name))
    return sorted(found)


def config_paths() -> list[Path]:
    roots = [Path.home() / ".local/share/Steam", Path.home() / ".steam/steam"]
    paths: list[Path] = []
    for root in roots:
        userdata = root / "userdata"
        try:
            users = list(userdata.iterdir())
        except OSError:
            continue
        for user in users:
            path = user / "config" / "localconfig.vdf"
            if path.is_file() and path not in paths:
                paths.append(path)
    return paths


def app_block(text: str) -> tuple[int, int] | None:
    """Return the text span of the app's launch-options block."""
    marker = f'"{APP_ID}"'
    start = text.find(marker)
    if start < 0:
        return None
    brace = text.find("{", start)
    if brace < 0:
        return None
    depth = 0
    in_quote = False
    escaped = False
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
                    return start, index + 1
    return None


def vdf_escape(value: str) -> str:
    return value.replace("\\", "\\\\").replace('"', '\\"')


def read_option(text: str) -> str | None:
    span = app_block(text)
    if span is None:
        return None
    block = text[span[0] : span[1]]
    match = re.search(
        r'(?m)^[ \t]*"LaunchOptions"[ \t]+"((?:[^"\\]|\\.)*)"', block
    )
    if not match:
        return None
    return match.group(1).replace('\\"', '"').replace("\\\\", "\\")


def set_option(text: str, option: str) -> str:
    span = app_block(text)
    if span is None:
        raise ValueError(f'app "{APP_ID}" was not found in Steam config')
    start, end = span
    block = text[start:end]
    pattern = re.compile(
        r'(?m)^([ \t]*)"LaunchOptions"[ \t]+"(?:[^"\\]|\\.)*"'
    )
    match = pattern.search(block)
    encoded = vdf_escape(option)
    if match:
        replacement = f'{match.group(1)}"LaunchOptions"\t\t"{encoded}"'
        block = block[: match.start()] + replacement + block[match.end() :]
    else:
        brace = block.find("{")
        line_end = block.find("\n", brace)
        if line_end < 0:
            raise ValueError("app block has no newline after its opening brace")
        bracket_line_start = block.rfind("\n", 0, brace) + 1
        indent_match = re.match(r"[ \t]*", block[bracket_line_start:])
        indent = (indent_match.group(0) if indent_match else "\t") + "\t"
        insertion = f'{indent}"LaunchOptions"\t\t"{encoded}"\n'
        block = block[: line_end + 1] + insertion + block[line_end + 1 :]
    return text[:start] + block + text[end:]


def write_config(path: Path) -> Path:
    original = path.read_text(encoding="utf-8")
    updated = set_option(original, OPTION)
    if updated == original:
        return path
    stamp = datetime.now().strftime("%Y%m%d-%H%M%S")
    backup = path.with_name(f"{path.name}.torque-backup-{stamp}")
    shutil.copy2(path, backup)
    temporary = path.with_name(f"{path.name}.torque-tmp")
    temporary.write_text(updated, encoding="utf-8")
    os.replace(temporary, path)
    return backup


def stop_steam() -> bool:
    if not pids_for("steam"):
        return True
    subprocess.run(["steam", "-shutdown"], check=False, timeout=20)
    deadline = time.monotonic() + 30.0
    while time.monotonic() < deadline:
        if not pids_for("steam"):
            return True
        time.sleep(0.25)
    return not pids_for("steam")


def start_steam() -> None:
    log = Path("/tmp/torque-steam-restart.log")
    with log.open("ab") as handle:
        handle.write(f"\n--- Torque Steam restart {datetime.now():%Y-%m-%d %H:%M:%S} ---\n".encode())
        subprocess.Popen(
            ["steam"],
            stdin=subprocess.DEVNULL,
            stdout=handle,
            stderr=subprocess.STDOUT,
            start_new_session=True,
            env=os.environ.copy(),
        )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--restart",
        action="store_true",
        help="close Steam first, install the option, then start Steam again",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="only report whether the launch option is configured",
    )
    parser.add_argument(
        "--config",
        type=Path,
        help="test against a specific localconfig.vdf without touching Steam",
    )
    args = parser.parse_args()

    paths = [args.config] if args.config else config_paths()
    if not paths:
        print("Torque: no Steam localconfig.vdf found", file=sys.stderr)
        return 1

    if args.check:
        failed = False
        for path in paths:
            option = read_option(path.read_text(encoding="utf-8"))
            print(f"{path}: {option or 'NOT CONFIGURED'}")
            failed = failed or option != OPTION
        return 1 if failed else 0

    if not args.config:
        game = pids_for(GAME_COMM, prefix=True)
        if game:
            print(
                "Torque: close Le Mans Ultimate before installing the Steam launch option",
                file=sys.stderr,
            )
            return 3
        if pids_for("steam") and not args.restart:
            print(
                "Torque: Steam is running. Use --restart to close it, install the "
                "option and start it again.",
                file=sys.stderr,
            )
            return 2
        if pids_for("steam") and not stop_steam():
            print("Torque: Steam did not exit; no config was changed", file=sys.stderr)
            return 4

    for path in paths:
        try:
            backup = write_config(path)
        except (OSError, ValueError) as exc:
            print(f"Torque: could not update {path}: {exc}", file=sys.stderr)
            return 1
        option = read_option(path.read_text(encoding="utf-8"))
        if option != OPTION:
            print(f"Torque: verification failed for {path}", file=sys.stderr)
            return 1
        print(f"Torque: Steam launch option installed in {path}")
        if backup != path:
            print(f"Torque: backup: {backup}")

    if not args.config and args.restart:
        start_steam()
        print("Torque: Steam restarted; the next LMU Play click will use the bridge")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
