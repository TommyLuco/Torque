# Torque

Force feedback you can feel, corner by corner.

Force feedback for **Le Mans Ultimate** on Linux, with correction the game and
the kernel driver do not provide: auto-centre, kerb and surface rumble, impacts,
slide and spin cues, and tyre weight when grip goes away.

Torque creates a virtual wheel from your real one, forwards the game's force
feedback to the wheel, and keeps all tuning in one place. It runs from the app
menu and starts with the game from Steam.

## What it needs

- A 64-bit Linux desktop with glibc 2.35 or newer. That covers Debian 12,
  Ubuntu 22.04 and 24.04, Fedora 40+, Arch, Bazzite and SteamOS 3. The same
  archive is used on all of them; tested on Debian 12 and Ubuntu 22.04.
- A force-feedback wheel that Linux already sees as an input device.
- The `uinput` kernel module and permission for your user to use `/dev/uinput`.
  The installer offers the one rule that grants this, and only asks for a
  password if your system needs it.
- A working desktop graphics driver.

No Python, no Qt, no `bwrap`, no build tools and no network access are needed at
install time or at run time.

## Install

One line, in the folder you downloaded the archive to:

    tar -xzf torque-1.2.0-linux-x86_64.tar.gz && ./torque-1.2.0-linux-x86_64/install.sh

That unpacks it and installs it for your user only. Running the same line again
upgrades in place and keeps your profiles, tuning and Steam setup. If you would
rather see the steps, they are `tar -xzf <archive>`, then `./install.sh` inside
the unpacked folder.

In a source checkout, `./install.sh` installs the release sitting in `dist/`
(run `make dist` first if it is missing).

It installs in these locations:

| What | Where |
| --- | --- |
| Program | `~/.local/share/torque/torque` |
| Command | `~/.local/bin/torque` |
| Menu entry | `~/.local/share/applications/torque.desktop` |
| Icon | `~/.local/share/icons/hicolor/scalable/apps/torque.svg` |
| State, logs | `~/.local/state/torque` |
| Profiles, tuning | `~/.config/torque` |

During install Torque also sets Steam's launch option for Le Mans Ultimate, in
every Steam user it finds, with a backup next to each config file. If Steam is
open it is closed briefly and reopened. If Le Mans Ultimate is running, the
Steam step is skipped with a message. The installer finishes by running
`torque doctor`, which prints exactly what is left to do — usually nothing.

Running `./install.sh` again is an upgrade: the program and menu entry are
replaced, and your profiles, tuning and Steam setup are kept.

If `~/.local/bin` is not on your `PATH`, the installer says so and tells you the
one line to add.

## Upgrading from FFB Lab

Torque is the same app under its new name. Upgrading moves your profiles and
tuning from `~/.config/ffblab` to `~/.config/torque`, replaces the old menu
entry, icon and command, and rewrites the Steam launch option, so there is
nothing to set up again. A bridge started by the old version keeps running
until it is stopped, and a game launch can still read its session.

## Play

1. Open **Torque** from the app menu.
2. Press **Play** in Steam with the wheel connected.

The launch option starts the bridge before Proton does, gives the game only the
virtual wheel, and leaves the real one hidden. The game sees the wheel name your
profile chooses, so its saved bindings still apply.

## The panel

The window is a dashboard, not a settings dialog: status pills, the launch
buttons and four columns of live tuning are visible at once.

- **Header**: game, bridge and auto-start pills, then **Launch LMU**, **Stop
  all**, **Invert FFB** and **Settings**. The subtitle names the wheel and the
  profile in use.
- **Steam strip**: whether the launch option is in place, with **Set up Steam**
  or **Remove Steam option**. It hides itself once the launch option is ready.
- **Wheel & profile**: pick the wheel and the profile, with **Load profile**,
  **Save profile** and **Export profile** for moving a setup between machines.
  The note under the selectors says how the profile treats the wheel.
- **Tuning**: every slider in four columns, grouped MASTER, AUTO-CENTER, IMPACT,
  KERB / RUMBLE and SLIDE / SPIN. A slider is saved and signalled to the
  daemons as soon as you let go, without restarting the game; **Apply** saves a
  number you typed. Click a value to type an exact number — percentages,
  `1.50×`, `6k u/s`, `5.4 km/h`.
  **Invert FFB** flips the force direction immediately.
- **Session** and **Recent FFB events** each show a one-line summary with a
  **Details** fold: process IDs, virtual and physical device nodes, telemetry
  state, and the latest spin, scrape, impact or traction lines.
- **Live telemetry**, **Restart** (Bridge, Torque, LMU, Everything) and
  **Output test** share the last row. **Everything** also closes and reopens
  the panel after LMU and the bridge are back. **Pulse wheel** sends a 1.2
  second constant force with no game needed.
- **Settings** covers app behaviour only: refresh rate, auto-start, how many
  events to keep, whether the Steam strip always shows, and whether stopping or
  restarting asks first. **Run doctor** is in the same window.

While the panel is open it follows a wheel being plugged in, starts the bridge
when it detects an LMU launch, and greys out actions that cannot work right
now.

## Profiles and tuning

A profile is the whole per-wheel setup: which device it matches, what name the
game should see, how the correction layer behaves, and the force settings.
Four ship ready: **Logitech G29**, **Logitech G923**, **Wheel with native
force feedback**, and **Generic wheel**. A connected G29 or G923 selects its
matching profile automatically; selection stays automatic unless you pin one.

Profiles are JSON files in `~/.config/torque/profiles`. The active profile is
turned into `~/.config/torque/tune.conf`, which is what the two real-time
daemons read. Tuning edits are saved into the active profile, so they survive a
restart.

    torque wheels                 # what is detected, and which profile wins
    torque profiles               # list, with the pinned one marked
    torque profiles select g29    # pin a profile
    torque profiles auto          # go back to automatic
    torque tune --get GAIN
    torque tune --set AUTOCENTER=0.30 GAIN=0.65
    torque pulse 0x4000 1500

The panel shows every setting with its range and unit, and clicking a value
lets you type the number you read. In a terminal, `torque tune` prints the
current values and `torque tune --set KEY=VALUE` changes them.

## Steam

The launch option Torque installs is:

    "<app dir>/torque" run %command%

Its exact form is in `torque steam status`. The file Steam keeps it in is
`userdata/<id>/config/localconfig.vdf` under every Steam installation
(native, Flatpak and Snap locations are all searched). Torque never writes it
while Steam is open, and always copies the file to
`localconfig.vdf.torque-backup-<timestamp>` first.

Torque also adjusts Le Mans Ultimate's own force-feedback profile once, so the
game sends a signed constant torque the bridge can shape instead of vendor
effects or an inverted signal. The two game files are backed up next to
themselves, and nothing is written while the game is running.

## Command line

    torque                  # the panel
    torque ensure           # start the bridge, no panel and no game
    torque launch           # start the bridge, then launch LMU through Steam
    torque relaunch         # quit LMU and the bridge, then launch LMU again
    torque restart          # restart the bridge with the saved tuning
    torque status           # what is running, which wheel and profile
    torque stop             # stop the bridge
    torque stop --all       # stop the bridge and quit LMU
    torque doctor           # check this machine
    torque steam setup      # (re)install the Steam launch option
    torque --version

`torque help` lists every command, and `torque steam status` prints the exact
launch option in use.

## Remove

    ./install.sh --uninstall

or `torque uninstall`. This stops the bridge, removes the program, command,
menu entry, icon, the udev rule (asking first) and the Steam launch option, and
**keeps** `~/.config/torque` — your profiles and tuning. Delete that folder
yourself if you want it gone too. The Steam option can only be removed while
Steam is closed; if Steam is open, uninstall says so and leaves it until next
time.

## If something is wrong

    torque doctor
    torque status
    torque wheels

`doctor` names each problem and the action that fixes it. Then:

- **No wheel found**: switch the wheel on and run `torque wheels` again.
- **`/dev/uinput` is missing or not writable**: run `torque setup` and approve
  the one password prompt, then log out and back in.
- **Steam still starts the old launcher**: close the game, then run
  `torque steam setup --restart`.
- **No force feedback**: hold the wheel and run `torque pulse 0x4000 1500`. If
  the rim moves, the game-side setup is the problem; check `torque steam
  status`.
- **The game sees two wheels**: this system blocks unprivileged namespaces;
  `doctor` warns. The bridge still works.
- **The bridge will not start**: `torque stop`, then `torque ensure`, and read
  `~/.local/state/torque/logs/uinput.log`.

Logs are in `~/.local/state/torque/logs` (`uinput.log`, `auto.log`,
`panel.log`). They contain no passwords.

## Coming from the old spike setup

The 1.0 Python panel and its shell launchers are gone; the project is C and Rust
only, with no interpreter involved at build or run time. Your `~/.config/torque`
works unchanged, and a game launch through the app can read the session of a
bridge that an older launcher started, so an upgrade does not interrupt play.
`spike/` now holds the C daemons' sources, the probes used to write them and
the behaviour notes in `spike/README-TORQUE.md`.

## Files

The download unpacks to the program, `install.sh`, this README and the licence.
The source repository adds:

| Path | What |
| --- | --- |
| `torque/` | the Rust program: panel, CLI, Steam and session handling |
| `torque/vendor/` | the two C daemons, embedded into the binary |
| `tuning/tuning.conf` | the single source of the tuning table |
| `spike/` | the C daemons' sources, probes and behaviour reference |
| `tools/` | container, daemon build, release and acceptance scripts |

## Build from source

Releases build inside the pinned Debian 12 container, so the binary needs no
newer than glibc 2.35 and the same file runs on Debian 12, Ubuntu 22.04 and
every newer desktop.

    make check      # rebuild the C daemons, check codegen, run the tests
    make dist       # dist/torque-<version>-linux-x86_64.tar.gz and its sha256
    make verify     # glibc floor and archive content checks

That needs `podman`; the image and the Rust toolchain are cached in named
volumes. `tools/acceptance.sh` then installs the archive as two fresh users
inside the same container and checks the whole user journey, including upgrade
and uninstall.

Users never run any of this: the archive ships a prebuilt binary.

## License

MIT. See [LICENSE](LICENSE).
