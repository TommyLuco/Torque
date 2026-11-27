# Torque

Force feedback you can feel, corner by corner.

![The Torque panel](docs/panel.png)

Force feedback for **Le Mans Ultimate** on Linux, with correction the game and
the kernel driver leave out: auto-centre, kerb and surface rumble, impacts,
slide and spin cues, and tyre weight when grip goes away.

Torque builds a virtual wheel from your real one, forwards the game's force
feedback to it, and keeps all tuning in one place. It opens from the app menu
and starts with the game from Steam.

## What it needs

- A 64-bit Linux desktop with glibc 2.35 or newer: Debian 12, Ubuntu 22.04 and
  24.04, Fedora 40+, Arch, Bazzite, SteamOS 3.
- A force-feedback wheel that Linux already sees as an input device.
- The `uinput` kernel module, and permission for your user to use `/dev/uinput`.
  The installer offers the one rule that grants it.
- A working desktop graphics driver.

No Python, no Qt, no `bwrap`, and no build tools or network access at install or
run time.

## Install

One line, in the folder you downloaded the archive to:

    tar -xzf torque-1.2.1-linux-x86_64.tar.gz && ./torque-1.2.1-linux-x86_64/install.sh

That installs for your user only. Running it again upgrades in place and keeps
your profiles, tuning and Steam setup. In a source checkout, `./install.sh`
installs the release sitting in `dist/` (run `make dist` first if it is
missing).

| What | Where |
| --- | --- |
| Program | `~/.local/share/torque/torque` |
| Command | `~/.local/bin/torque` |
| Menu entry, icon | `~/.local/share/applications/torque.desktop` |
| State, logs | `~/.local/state/torque` |
| Profiles, tuning | `~/.config/torque` |

Install also sets Steam's launch option for Le Mans Ultimate in every Steam user
it finds, backing up each config first and closing Steam briefly to do it. It
finishes with `torque doctor`, which names exactly what is left to do — usually
nothing.

## Play

1. Open **Torque** from the app menu.
2. Press **Play** in Steam with the wheel connected.

The launch option starts the bridge before Proton does, gives the game only the
virtual wheel, and leaves the real one hidden. The game sees the wheel name your
profile chooses, so its saved bindings still apply.

## The panel

Status pills, launch buttons and four columns of live tuning on one screen.

- **Header**: game, bridge and auto-start pills, then **Launch LMU**, **Stop
  all**, **Invert FFB** and **Settings**.
- **Wheel & profile**: pick the wheel and profile, with **Load**, **Save** and
  **Export profile** for moving a setup between machines.
- **Tuning**: every slider in four columns — MASTER, AUTO-CENTER, IMPACT,
  KERB / RUMBLE and SLIDE / SPIN. Letting go of a slider saves it and signals
  the daemons without restarting the game; **Apply** saves a number you typed.
- **Session**, **Recent FFB events**, **Live telemetry**, **Restart** (bridge,
  app, game or everything) and **Output test** — **Pulse wheel** sends a 1.2 s
  constant force with no game needed.

While it is open the panel follows a wheel being plugged in, starts the bridge
when it detects an LMU launch, and greys out actions that cannot work right now.

## Profiles and tuning

A profile is the whole per-wheel setup: which device it matches, what name the
game should see, how the correction layer behaves, and the force settings. Four
ship ready — **Logitech G29**, **Logitech G923**, **Wheel with native force
feedback** and **Generic wheel**. A connected G29 or G923 selects its matching
profile automatically unless you pin one.

Profiles are JSON files in `~/.config/torque/profiles`. The active one becomes
`~/.config/torque/tune.conf`, which is what the two real-time daemons read, and
tuning edits are saved back into the profile, so they survive a restart.

    torque wheels                 # what is detected, and which profile wins
    torque profiles select g29    # pin a profile
    torque tune --set AUTOCENTER=0.30 GAIN=0.65
    torque pulse 0x4000 1500      # move the rim, no game needed

## Steam

The launch option Torque installs is `"<app dir>/torque" run %command%`;
`torque steam status` prints the exact form. It lives in
`userdata/<id>/config/localconfig.vdf` under every Steam installation, native,
Flatpak and Snap locations all included. Torque never writes it while Steam is
open, and always copies the file to
`localconfig.vdf.torque-backup-<timestamp>` first.

Torque also adjusts Le Mans Ultimate's own force-feedback profile once, so the
game sends a signed constant torque the bridge can shape instead of vendor
effects or an inverted signal. Both game files are backed up next to themselves,
and nothing is written while the game is running.

## Command line

    torque            # the panel     torque status    # what is running
    torque ensure     # bridge only   torque restart   # bridge, saved tuning
    torque launch     # bridge + LMU  torque stop      # stop the bridge
    torque relaunch   # both again    torque doctor    # check this machine

`torque help` lists every command, including `torque steam setup` for
(re)installing the launch option.

## If something is wrong

    torque doctor
    torque status
    torque wheels

`doctor` names each problem and the action that fixes it. Then:

- **No wheel found**: switch the wheel on and run `torque wheels` again.
- **`/dev/uinput` missing or not writable**: run `torque setup`, approve the one
  password prompt, then log out and back in.
- **Steam still starts the old launcher**: close the game, then
  `torque steam setup --restart`.
- **No force feedback**: hold the wheel and run `torque pulse 0x4000 1500`. If
  the rim moves, the game-side setup is the problem — check
  `torque steam status`.
- **The game sees two wheels**: this system blocks unprivileged namespaces;
  `doctor` warns. The bridge still works.
- **The bridge will not start**: `torque stop`, then `torque ensure`, and read
  `~/.local/state/torque/logs/uinput.log`.

Logs are in `~/.local/state/torque/logs` (`uinput.log`, `auto.log`,
`panel.log`) and contain no passwords.

## Remove

    ./install.sh --uninstall

or `torque uninstall`. This stops the bridge and removes the program, command,
menu entry, icon, the udev rule (asking first) and the Steam launch option, and
**keeps** `~/.config/torque` — your profiles and tuning. Delete that folder
yourself if you want it gone too.

## Build from source

Releases build inside the pinned Debian 12 container, so the binary needs no
newer than glibc 2.35 and the same file runs on Debian 12, Ubuntu 22.04 and
every newer desktop.

    make check      # rebuild the C daemons, check codegen, run the tests
    make dist       # dist/torque-<version>-linux-x86_64.tar.gz and its sha256
    make verify     # glibc floor and archive content checks

That needs `podman`; the image and Rust toolchain are cached in named volumes.
`tools/acceptance.sh` then installs the archive as two fresh users inside the
same container and walks the whole journey, including upgrade and uninstall.
Users never run any of this: the archive ships a prebuilt binary.

The sources are `torque/` (the Rust program), `torque/vendor/` (the two C
daemons, embedded into the binary), `tuning/tuning.conf` (the single source of
the tuning table), `spike/` (the daemons' sources, probes and behaviour
reference) and `tools/` (container, build, release and acceptance scripts).

## License

MIT. See [LICENSE](LICENSE).
