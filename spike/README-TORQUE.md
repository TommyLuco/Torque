# Torque — live Torque bridge (first working slice)

## GUI control panel
Start everything from the desktop control panel:

    ./spike/torque-gui.py

It starts and stops the stack, edits the shared settings in
`spike/torque-tune.conf`, shows live telemetry/events, and can pulse the wheel for
a quick output check. The **Invert Torque** button flips the bridge's force
direction without restarting: it writes `INVERT` to the tuning file and signals
both daemons. It changes the bridge output only; LMU's saved controller profile
is left alone. The installed menu entry is **Torque** under Utilities; the
source launcher is `spike/torque-gui.desktop`.

## Build the daemons
The two C daemons and the shared telemetry reader are built from source with:

    make -C spike

That rebuilds `spike/uinput-ff-proxy` and `spike/torque-auto`, which is what the
GUI, the Steam wrapper and the scripts run. `make -C spike clean` removes them.
The window, tuning model, system helpers and shared widgets live in
`spike/torque_gui/`; process and pidfile helpers for the scripts live in
`spike/torque-lib.sh`.

## Check what the tuning does
`./spike/torque-tune-check.py` sweeps every setting across its range and prints
the force it produces for a stated probe, with no game and no wheel movement.
`--speed 0` shows the standstill torque curve; `--strict` exits non-zero if a
lever has no effect. The bottom of the report reads the bridge logs and says
whether the running daemons loaded the file and which effect types actually
arrive, and warns when a daemon predates its rebuilt binary. It mirrors the
daemons' formulas, so treat a row as a prediction, not as a measurement of the
rim.

## What is running
`uinput-ff-proxy` creates a virtual wheel with the same VID/PID, axes, buttons and
FF capabilities as the real one, forwards input to it, and forwards every FF
effect it receives to the real wheel. No wheel is compiled in: the node, the
identity the game sees and the correction backend all come from the profile, so
the same build drives a G29, a T300 or a direct-drive base. On this machine the
G29 profile presents the short name `Logitech G29` because LMU keys its saved
wheel bindings to that name.

## Other wheels and profiles
The **WHEEL & PROFILE** card at the top of the panel lists what is plugged in
and which profile claims it, and switching either entry selects that setup. A
profile is the whole per-wheel contract, stored as JSON in
`~/.config/torque/profiles/`:

- `match` - vendor, product, name prefix and kernel driver it applies to
- `virtual` - the identity the game should see; empty means "keep the wheel's
  own name", which is right for anything a game has not seen before
- `backend` - how the correction layer has to behave for that wheel's driver
- `game` - the game-side profile bits (LMU's wheel entry name prefix)
- `tune` - the force settings, i.e. what the TUNING card edits

Three profiles ship seeded: **Logitech G29** (your current tuning, constant-force
bridge), **Wheel with native force feedback** (hid-universal-pidff, hid-tmff2,
hid-fanatecff, hid-logitech-hidpp) and **Generic wheel** (fallback that uses the
constant path every FF driver renders). Selection is automatic unless you pin
one; **Save profile** keeps a tuned setup of your own, **Export profile** writes
the active one out to a `.json` file, and **Load profile** brings one in from such
a file (hand-written or copied from another machine).

The backend is what makes a new wheel work without code:

| Situation | What the profile switches |
| --- | --- |
| Driver only draws constants (`hid-lg4ff` through `ff-memless`) | textures and auto-center are synthesised as constants |
| Driver renders periodic/condition effects itself | game effects pass through, and the sidecar is not started at all |
| Driver implements gain | the game's gain is forwarded instead of the bridge overriding it |
| Hardware centering is wanted | the wheel's own `FF_AUTOCENTER` is left alone |
| Torque needs mirroring | `INVERT` starts at the profile's value, and the Invert Torque button still flips it live |

Switching profile does not touch the daemons' code or the game install: the
profile is materialised into `~/.config/torque/tune.conf` plus a few `TORQUE_*`
variables when the bridge starts. `spike/torque-tune.conf` remains as the fallback
and as the seed for the G29 profile.

The shell scripts ask rather than guess:

    ./spike/torque-wheels.py --list        # detected wheels, nodes, driver, range
    ./spike/torque-wheels.py --env         # what the launchers export
    ./spike/torque-wheels.py --json        # resolved profile + wheel
    ./spike/torque-wheels.py --select native
    ./spike/torque-wheels.py --auto

The bridge can be started by the GUI or full launcher, and the Steam wrapper
starts it automatically when needed. While Torque is open, it also watches for
LMU's Steam launch and starts `torque-ensure.sh` automatically. The Steam launch
option remains useful when Torque is closed and for hiding the physical wheel
before Proton starts. Check it with:

    ./spike/torque-status.sh

## Launch LMU through the bridge
The normal Steam **Play** button only uses the bridge when this game's Steam
launch option is configured once:

    /var/home/fred/Projects/Torque/spike/lmu-run.sh %command%

`lmu-run.sh` calls `torque-ensure.sh` before Proton starts. That starts the proxy
and sidecar if they are not already running, then gives the game only the
virtual wheel. The Steam launch does **not** open Torque. The game sees
`Logitech G29`, loads the existing steering bindings, creates its three Torque
effects, and the proxy starts them on the physical wheel.

Torque can be opened separately at any time to monitor or tune a Steam launch;
the GUI detects an externally started LMU. The GUI's **Launch LMU** button is
optional and uses the same launcher path.

## Feel it now (no game)
Hold the wheel and run:

    ./spike/test-force.sh 0x5000 2000

That is a 2 s constant force at ~63% level. Stop the proxy at any time with:

    ./spike/torque-stop.sh

## If you launch from Steam
1. Quit LMU completely. This is only needed the first time, to change Steam's
   launch option.
2. Steam → Le Mans Ultimate → Properties → Launch Options, paste:

       /var/home/fred/Projects/Torque/spike/lmu-run.sh %command%

3. Launch LMU normally, get in the car, and keep LMU focused. The wrapper starts
   the bridge; leave Torque closed if you want. Open it later to monitor tuning.

`lmu-run.sh` hides the real wheel's `event3`/`hidraw0` inside the game sandbox,
exposes the virtual wheel, and works inside Steam's Proton runtime via the host
`bwrap` at `/run/host/usr/bin/bwrap`. It never starts the Torque GUI.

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

Environment overrides for `torque-auto`, set from the profile by `torque-sidecar.sh`:

    TORQUE_AUTO_EVENT=/dev/input/eventN  # wheel node, from detection
    TORQUE_AUTOCENTER_MODE=constant      # constant | spring | both | off
    TORQUE_TEXTURES=1                    # 0: the driver renders textures itself
    TORQUE_AC_SIGN=-1                    # restoring-force direction for this wheel
    TORQUE_HARDWARE_AUTOCENTER=0         # 1: leave the wheel's own centering alone
    TORQUE_GAIN_OWNER=bridge             # bridge | driver
    TORQUE_INVERT=1                      # startup default; INVERT in the tuning file wins

`constant` is the default and the only mode that works on this wheel. The status
line in `/tmp/torque-auto.log` ends in `ac=<level>` so you can confirm the force
is being applied.

## Confirm traffic
While driving:

    tail -f /tmp/torque-uinput.log

You should see `UPLOAD` and `START` lines as LMU sends its three Torque effects
(steering vibe, alternate vibe, jolt) plus the main steering torque. LMU
re-uploads its torque on every physics tick, so by default the proxy prints one
representative line per second for each of those and suppresses the rest.For the complete per-update stream, start the bridge with `TORQUE_VERBOSE=1`, for
example `TORQUE_VERBOSE=1 ./spike/torque-ensure.sh`.

The `stats:` line also reports the torque range the bridge actually sent since
the previous line (`out=lo..hi` in effect counts). A range that collapses
towards 0 while the game still reports torque is the bridge, not the game. Note
that **Slew limit** only caps how fast the force *builds*: a release or a
direction change is never rate-limited, because at ~80 uploads a second a cap on
the way back would keep the rim chasing zero through every fast direction
change, which is exactly where the wheel has to be loaded.

## Current status
- LMU creates `torque steering vibe`, `alternate torque steering vibe`, and `torque jolt`
  and activates all three; the proxy maps and starts all three on the real wheel.
- The proxy log should show `UPLOAD` and `START` lines and `effects=3`.
- This slice is pass-through, not yet filtered. The tuning chain and UI are next.
- Effects are started when uploaded so the wheel works even if the game does not
  deliver separate playback events. This can produce a hold in menus.
