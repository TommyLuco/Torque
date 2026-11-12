#!/usr/bin/env python3
"""Resolve the wheel and the profile the bridge should run with.

The shell launchers call this instead of hardcoding an event node:

    ./spike/torque-wheels.py --env      # KEY='value' lines, ready to export
    ./spike/torque-wheels.py --list     # detected wheels as JSON
    ./spike/torque-wheels.py --json     # resolved profile + wheel as JSON
    ./spike/torque-wheels.py --select native
    ./spike/torque-wheels.py --auto     # forget the pinned profile

Everything the launcher needs comes from --env, which also materialises the
active profile's tuning file, so a profile change never needs a rebuild.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from torque_gui import profiles, wheels  # noqa: E402


def _resolve():
    detected = wheels.detect()
    wheel = wheels.preferred(detected)
    slug, profile = profiles.resolve(wheel)
    return detected, wheel, slug, profile


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--env", action="store_true",
                        help="print KEY='value' lines for the launcher")
    parser.add_argument("--list", action="store_true",
                        help="print detected wheels as JSON")
    parser.add_argument("--json", action="store_true",
                        help="print the resolved profile and wheel as JSON")
    parser.add_argument("--profiles", action="store_true",
                        help="print every profile as JSON")
    parser.add_argument("--select", metavar="SLUG",
                        help="pin a profile for future launches")
    parser.add_argument("--auto", action="store_true",
                        help="clear the pinned profile")
    args = parser.parse_args(argv)

    if args.select is not None:
        if args.select not in profiles.list_slugs():
            print(f"unknown profile: {args.select}", file=sys.stderr)
            return 2
        profiles.set_active(args.select)
        print(f"profile pinned: {args.select}")
        return 0
    if args.auto:
        profiles.set_active(None)
        print("profile selection: auto")
        return 0
    if args.list:
        print(json.dumps([wheel.as_dict() for wheel in wheels.detect()], indent=2))
        return 0
    if args.profiles:
        print(
            json.dumps(
                [{"slug": slug, "name": profile["name"]}
                 for slug, profile in profiles.all_profiles()],
                indent=2,
            )
        )
        return 0

    detected, wheel, slug, profile = _resolve()
    if args.json:
        print(
            json.dumps(
                {
                    "profile": {"slug": slug, **profile},
                    "wheel": wheel.as_dict() if wheel else None,
                    "wheels": [item.as_dict() for item in detected],
                },
                indent=2,
            )
        )
        return 0

    if not wheel:
        print("no force-feedback device found", file=sys.stderr)
        return 1
    for line in profiles.shell_env(profile, wheel, slug):
        print(line)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
