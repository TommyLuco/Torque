#!/usr/bin/env python3
"""Make the proxy use a direction the wheel actually applies.

The G29/ff_memless path ignores a constant effect with direction 0; the sidecar
already uploads its own constant effect as 0x4000. Games (including LMU) can
send 0. Normalise only the directional force types, before the optional invert,
so the physical wheel gets a usable vector. The reference source stays in
spike/; this runs on the build copy.
"""
import sys

path = sys.argv[1]
text = open(path, encoding="utf-8").read()

helper = """
static void normalise_direction(struct ff_effect *e) {
    if (e->direction == 0 &&
        (e->type == FF_CONSTANT || e->type == FF_PERIODIC || e->type == FF_RAMP))
        e->direction = 0x4000;
}
"""
needle = "static void handle_uinput(const struct input_event *ev) {"
if "normalise_direction" not in text:
    text = text.replace(needle, helper + "\n" + needle, 1)

old = "                if (g_invert) invert_effect(&pe);"
new = "                normalise_direction(&pe);\n                if (g_invert) invert_effect(&pe);"
count = text.count(old)
if count != 2:
    raise SystemExit(f"proxy direction patch: expected 2 invert sites, found {count}")
text = text.replace(old, new)

open(path, "w", encoding="utf-8").write(text)
