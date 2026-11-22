# Torque — C daemons and tuning reference

This directory holds the two C daemons' sources plus the low-level probes used
while they were written. The shipped program is the Rust app in `torque/`; it
builds these sources, embeds the binaries and extracts them at runtime, so
nothing here is started by hand during normal use. There is no Python in the
project: the panel, the profile resolver and the Steam setup are Rust.

## Build the daemons

    make -C spike

That writes `spike/uinput-ff-proxy` and `spike/torque-auto`, useful for
debugging against a real wheel. The release build uses
`tools/build-daemons.sh`, which compiles the same sources into
`torque/vendor/` with per-user paths and checks their glibc floor.

## What the two daemons are

`uinput-ff-proxy` creates a virtual wheel with the same VID/PID, axes, buttons
and FF capabilities as the real one, forwards input to it, and forwards every
FF effect it receives to the real wheel. No wheel is compiled in: the node, the
identity the game sees and the correction backend all come from the profile the
app materialises into `TORQUE_*` variables, so the same build drives a G29, a
T300 or a direct-drive base.

`torque-auto` is the sidecar that adds what a driver cannot render itself. It is
only started for wheels whose driver needs it (the profile says so).

## Check what the tuning does

    cargo run --bin torque-tune-check

Every setting is swept across its range while the rest stay at the tuning file's
values, and each row prints the force it predicts for a stated probe. `--speed 0`
shows the standstill torque curve; `--strict` exits non-zero if a lever has no
effect. The bottom of the report reads the daemon logs and says whether the
running bridge loaded the file, which effect types actually arrive, and warns
when a daemon predates the extracted binary. The rows mirror the formulas below,
so treat a row as a prediction, not as a measurement of the rim.

## Auto-center

hid-lg4ff reports `FF_SPRING`/`FF_DAMPER` but renders effects through
`ff-memless`, which only draws constant, periodic and ramp effects. A spring
effect therefore uploads and starts without error and then does nothing. The
sidecar's auto-center is a constant force re-computed from the wheel position at
100 Hz, so the wheel is actually pulled back to center. The **Auto-center**
slider scales that force; the damper is folded into the same effect there.

The force is zero inside ~1.5 degrees of center and grows with deflection, and it
always brakes the wheel's own movement. That keeps the return smooth instead of
snapping through the middle and kicking back the other way.

Rim friction is larger than the proportional force at small angles, so a wheel
standing still gets an extra push that ramps in over ~0.4 s and disappears again
as soon as the wheel moves. That is what lets a low Auto-center setting still
return fully to the middle, without making the wheel stiff while driving. The
extra push scales with the Auto-center slider, so 0 really is off and every
setting in between has a distinct force.

The force also follows grip. LMU's aligning torque is what centres the rim, so
the part that disappears when the tyres let go is exactly the centring cue: the
sidecar applies more of the Auto-center slider the less grip there is — the
slider itself at full grip, up to 1.75× of it once the tyre has gone, capped at
a full-scale slider so it cannot saturate the motor or fight the counter-steer.
The grip loss it follows is the same measure the weight below uses, so the two
channels agree about how much grip is left.

## Weight when grip goes

LMU's steering torque is derived from tyre self-aligning torque, so the rim goes
light exactly when the fronts stop working: a crest, a weight transfer, cold
tyres, or simply past the limit. The player then adds lock with no cue that the
tyre has nothing left, and that extra lock is what snaps the car the moment
grip returns.

`torque-auto` fills that hole on the channel it already owns. "Missing" is measured
against the torque this corner itself has been making: below 60% of that recent
peak counts as loss, so a car that honestly makes 3 Nm at 40 km/h is left alone
and only a real collapse puts weight back. The reference is short-lived, because
holding on to it kept calling grip loss on the exit of every corner, after the
wheel had been unwound and the tyre was working again. How much is put back is
sized from the car too: a share of the peak torque, scaled by speed, so a slow
corner gets a light hand and a fast one gets real weight - then the share tapers
back above 120 km/h, where the bridge is already lifting the game's own torque
and the two together over-drove the rim.

Four things happen together, only while the loss lasts and the wheel is turned:

- weight back towards centre, firmest with lock (**Tyre weight**; 0.5 is about
  half of what the car was making, 1.0 replaces it);
- beyond **Tyre lock knee** (% of lock) resistance grows with every further
  degree, because a real rim gets heavier past the peak instead of free. That is
  the cue which says stop winding lock on;
- moving the wheel further from centre is damped, unwinding it is not, so the
  counter-steer that gets the car back stays quick;
- the column itself gets friction, so the rim still resists being turned while
  the tyre's torque crosses zero - which is most of a chicane, and the one
  window a centering force cannot cover. It fades out on a still wheel and
  opposes motion both ways, so it cannot steer the car;
- the slide texture runs from grip loss as well as wheel slip, at a level the
  **Slide** sliders set. Understeer is otherwise the one failure that arrives in
  silence, and a quiet rim cannot be read. It yields to the torque LMU is
  already sending - a rumble added to a loaded corner pushed the constant sum
  past full scale, so the rim buzzed and lost the steady force underneath it;
- a small column resistance is always present once the car is moving, because
  the game's torque in a fast lane change sits under the wheel's nose. It is
  proportional to how quickly the rim is turned, so it reads as substance and
  not as a pull towards either side.

The weight rises in about 60 ms so the tyre letting go is felt at once, and
comes back out over **Tyre weight release** (250 ms by default) so the rim does
not snatch when the game's torque returns. Normal driving stays honest: the
weight is scaled by how much torque is actually missing, the grip-loss friction
needs the wheel to be moving and the car to have been cornering, and the
always-on column resistance is silent on a still wheel. Set **Tyre weight** to 0
to disable all of it.

For comparison, LMU on Windows sends the same steering shaft torque and goes
just as light; what differs is that the game's *Minimum Steering Torque* lifts
the very small forces, and the wheel's own driver centering spring is still on.
The bridge switches the hardware spring off (`FF_AUTOCENTER 0`) so the game owns
the rim, which is why the software replacement has to carry this itself.

Environment overrides for `torque-auto`, set from the active profile by the app:

    TORQUE_AUTO_EVENT=/dev/input/eventN  # wheel node, from detection
    TORQUE_AUTOCENTER_MODE=constant      # constant | spring | both | off
    TORQUE_TEXTURES=1                    # 0: the driver renders textures itself
    TORQUE_AC_SIGN=-1                    # restoring-force direction for this wheel
    TORQUE_HARDWARE_AUTOCENTER=0         # 1: leave the wheel's own centering alone
    TORQUE_GAIN_OWNER=bridge             # bridge | driver
    TORQUE_INVERT=1                      # startup default; INVERT in the tuning file wins

`constant` is the default and the only mode that works on this wheel. The status
line in the sidecar log ends in `ac=<level>` so you can confirm the force is
being applied. Logs live in `~/.local/state/torque/logs/` (`uinput.log`,
`auto.log`).

## Confirm traffic

While driving:

    tail -f ~/.local/state/torque/logs/uinput.log

You should see `UPLOAD` and `START` lines as LMU sends its three Torque effects
(steering vibe, alternate vibe, jolt) plus the main steering torque. LMU
re-uploads its torque on every physics tick, so by default the proxy prints one
representative line per second for each of those and suppresses the rest. For
the complete per-update stream, start the bridge with `TORQUE_VERBOSE=1`.

The `stats:` line also reports the torque range the bridge actually sent since
the previous line (`out=lo..hi` in effect counts). A range that collapses
towards 0 while the game still reports torque is the bridge, not the game. Note
that **Slew limit** only caps how fast the force *builds*: a release or a
direction change is never rate-limited, because at ~80 uploads a second a cap on
the way back would keep the rim chasing zero through every fast direction
change, which is exactly where the wheel has to be loaded.

## The other probes here

`ff-probe`, `ffkick`, `ffkick2`, `hidspy` and `uhid-*` are standalone C tools
used to discover the wheel's behaviour; they are not part of the product.
`test-force.sh` pulses the wheel through a running bridge using `ffkick2`.
`torque-status.sh`, `torque-stop.sh` and `torque-stop-all.sh` are shell helpers
for a bridge started by hand from this directory.
