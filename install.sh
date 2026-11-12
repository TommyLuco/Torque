#!/bin/sh
# Torque installer.
#
# No root, no network, no build step: it copies the binary into the XDG app
# directory, lets the app install its own menu entry and icon, then runs the
# app's doctor and prints what is left to do.
#
#   ./install.sh              install or upgrade
#   ./install.sh --uninstall  remove the app, keeping your profiles
#
# Safe anywhere: run it from ~/Downloads, from a path with spaces, or twice.
set -eu

say() { printf '%s\n' "$*"; }
die() { printf 'Torque: %s\n' "$*" >&2; exit 1; }

HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
DATA_HOME=${XDG_DATA_HOME:-$HOME/.local/share}
BIN_HOME=${XDG_BIN_HOME:-$HOME/.local/bin}
APP_DIR="$DATA_HOME/torque"
BINARY="$APP_DIR/torque"
LINK="$BIN_HOME/torque"
SOURCE="$HERE/torque"
# Three layouts are supported: the unpacked archive (binary beside this
# script), a source checkout that has been built, and a source checkout that
# carries a release in dist/. In a checkout, `torque` is the source directory.
if [ ! -f "$SOURCE" ] && [ -f "$HERE/torque/target/release/torque" ]; then
    SOURCE="$HERE/torque/target/release/torque"
fi
if [ ! -f "$SOURCE" ]; then
    for candidate in "$HERE"/dist/torque-*/torque; do
        if [ -f "$candidate" ]; then
            SOURCE="$candidate"
            break
        fi
    done
fi

if [ "${1:-}" = "--uninstall" ] || [ "${1:-}" = "-u" ]; then
    if [ -x "$LINK" ]; then
        exec "$LINK" uninstall
    fi
    # The command is gone but files may remain: remove what this script made.
    if [ -f "$BINARY" ]; then
        "$BINARY" uninstall --yes
        exit 0
    fi
    say "Torque is not installed here."
    exit 0
fi

[ -f "$SOURCE" ] || die "no torque binary found. Unpack the archive and run ./install.sh there, or in a source checkout run 'make dist' first"
[ -x "$SOURCE" ] || chmod +x "$SOURCE" 2>/dev/null || true

mkdir -p "$APP_DIR" "$BIN_HOME" || die "cannot create $APP_DIR"

# Copy through a temporary name so an interrupted upgrade cannot leave a
# half-written binary behind.
TEMP="$APP_DIR/.torque.new.$$"
cp "$SOURCE" "$TEMP" || die "cannot copy the binary to $APP_DIR"
chmod 755 "$TEMP"
mv -f "$TEMP" "$BINARY"

say "Torque $("$BINARY" --version 2>/dev/null | awk '{print $2}') installed to $BINARY"

# The app installs the menu entry, icon and symlink, offers the single optional
# password prompt, then prints its own doctor report.
if ! "$BINARY" setup --auto; then
    say ""
    say "Torque is installed but its checks found something to fix (above)."
    exit 1
fi

case ":${PATH:-}:" in
    *":$BIN_HOME:"*) ;;
    *)
        say ""
        say "One last thing: $BIN_HOME is not on your PATH."
        say "Log out and back in, or run: export PATH=\"$BIN_HOME:\$PATH\""
        ;;
esac

say ""
say "Open Torque from your app menu, or run: $LINK"
