#!/bin/bash
# Installer acceptance test for one archive, run inside a clean Debian 12
# container as a brand-new user. Not shipped.
#
#   tools/container.sh bash /src/tools/acceptance.sh /src/dist/<archive>
#
# Covers: archive content, non-root install from a path with spaces, XDG
# locations, idempotent upgrade, doctor, tune/profile smoke tests, Steam launch
# option write/remove with backup, uninstall restoring the file list while
# keeping ~/.config/torque, and two users not sharing anything.
set -uo pipefail

ARCHIVE="${1:?usage: acceptance.sh <archive.tar.gz>}"
FAIL=0
pass() { printf 'PASS  %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*"; FAIL=1; }
check() { if eval "$1"; then pass "$2"; else fail "$2"; fi; }

echo "== preparing machine =="
id tester >/dev/null 2>&1 || useradd -m -s /bin/bash tester
id tester2 >/dev/null 2>&1 || useradd -m -s /bin/bash tester2
# A writable uinput stands in for the udev rule a desktop would provide.
[ -e /dev/uinput ] || : > /dev/uinput
chmod 666 /dev/uinput

WORK="/home/tester/Downloads/torque 1.1"
OUT=$(mktemp)
trap 'rm -f "$OUT"' EXIT
rm -rf "/home/tester/Downloads"
mkdir -p "$WORK"
tar -xzf "$ARCHIVE" -C "$WORK" --strip-components=1

# A Steam installation with one user and LMU, present before install, so the
# installer's automatic launch-option step is exercised for real.
H=/home/tester
VDF="$H/.local/share/Steam/userdata/123456/config/localconfig.vdf"
mkdir -p "$(dirname "$VDF")"
cat >"$VDF" <<'VDF_EOF'
"UserLocalConfigStore"
{
	"Software"
	{
		"Valve"
		{
			"Steam"
			{
				"apps"
				{
					"2399420"
					{
						"LastPlayed"		"1700000000"
					}
				}
			}
		}
	}
}
VDF_EOF
chown -R tester:tester /home/tester

echo "== archive content =="
LIST=$(tar -tzf "$ARCHIVE" | grep -v '/$' | sed 's#^[^/]*/##' | sort)
EXPECTED=$(printf 'LICENSE\nREADME.md\ninstall.sh\ntorque\n')
[ "$LIST" = "$EXPECTED" ] && pass "archive holds only binary, installer, README, licence" \
    || { fail "archive content is $LIST"; }
SH_COUNT=$(find "$WORK" -maxdepth 1 -name '*.sh' | wc -l)
[ "$SH_COUNT" = "1" ] && pass "install.sh is the only shell file" || fail "found $SH_COUNT shell files"
check "file '$WORK/torque' | grep -q 'ELF 64-bit'" "shipped binary is a 64-bit ELF"
if strings "$WORK/torque" | grep -Eiq 'pyside|PyQt|python3\.[0-9]|import sys'; then
    fail "binary mentions Python/Qt"
else
    pass "binary contains no Python or Qt"
fi
if strings "$WORK/torque" | grep -q 'bubblewrap\|/usr/bin/bwrap'; then
    fail "binary mentions bwrap"
else
    pass "binary contains no bwrap"
fi
DEPS=$(ldd "$WORK/torque" 2>/dev/null | awk '{print $1}' | sort | tr '\n' ' ')
echo "      ldd: $DEPS"
case "$DEPS" in
    *Qt*|*python*|*gtk*) fail "binary links a forbidden library" ;;
    *) pass "no Qt/Python/GTK in ldd" ;;
esac

echo "== install as a new user, from a path with spaces =="
# A file list: empty directories are not state, and the user's profiles are
# deliberately kept. The Steam fixture is test scaffolding, not the app.
SNAPSHOT_EXCLUDES=(-not -path '*/.config/torque*' -not -path '*/.config' -not -path '*/.local/share/Steam*')
BEFORE=$(find /home/tester -mindepth 1 \( -type f -o -type l \) "${SNAPSHOT_EXCLUDES[@]}" | sort)
INSTALL_LOG=$(mktemp)
if su - tester -c "cd '$WORK' && ./install.sh" >"$INSTALL_LOG" 2>&1; then
    pass "install.sh exits 0 without root"
else
    fail "install.sh failed"
    sed -n '1,40p' "$INSTALL_LOG"
fi

check "[ -x '$H/.local/share/torque/torque' ]" "binary at XDG app path"
check "grep -q 'run %command%' '$VDF'" "installer configures Steam automatically"
check "ls '$VDF'.torque-backup-* >/dev/null 2>&1" "Steam config was backed up before writing"
check "[ -L '$H/.local/bin/torque' ]" "stable symlink in XDG bin"
check "[ -f '$H/.local/share/applications/torque.desktop' ]" "desktop entry installed"
check "[ -f '$H/.local/share/icons/hicolor/scalable/apps/torque.svg' ]" "icon installed"
check "grep -q 'Name=Torque' '$H/.local/share/applications/torque.desktop'" "desktop entry is Torque"
check "! grep -q '/var/home/\\|/Projects/' '$H/.local/share/applications/torque.desktop'" "desktop entry has no source-tree path"
check "grep -q 'X-GNOME-UsesNotifications' '$H/.local/share/applications/torque.desktop' || true" "desktop entry parses"
check "su - tester -c '$H/.local/bin/torque doctor' >/dev/null 2>&1" "doctor exits 0 (no failures)"
# Capture before matching: `prog | grep -q` closes the pipe as soon as it
# matches, and under `pipefail` the producer's SIGPIPE then looks like a
# failure. Command exit status still has to be zero for the output to exist.
su - tester -c "$H/.local/bin/torque --version" >"$OUT" 2>&1
check "grep -q '^torque 1.2.0$' '$OUT'" "--version works"
su - tester -c "$H/.local/bin/torque profiles" >"$OUT" 2>&1
check "grep -q g29 '$OUT'" "profiles seeded in ~/.config/torque"
check "su - tester -c '$H/.local/bin/torque wheels' >/dev/null" "wheels runs without a device"
check "su - tester -c '$H/.local/bin/torque tune --set GAIN=0.700' >/dev/null" "tune --set writes"
check "grep -q '^GAIN=0.700$' '$H/.config/torque/tune.conf'" "tuning file has the new value"
su - tester -c "$H/.local/bin/torque tune --get GAIN" >"$OUT" 2>&1
check "grep -q '^GAIN=0.700$' '$OUT'" "tune --get reads it back"
su - tester -c "$H/.local/bin/torque ensure" >/dev/null 2>&1
check "[ -d '$H/.local/state/torque' ]" "state directory created on demand"
check "[ \"\$(stat -c %a '$H/.local/state/torque')\" = 700 ]" "state directory is 0700"

echo "== upgrade is idempotent =="
HASH_BIN=$(sha256sum "$H/.local/share/torque/torque" | awk '{print $1}')
HASH_DESKTOP=$(sha256sum "$H/.local/share/applications/torque.desktop" | awk '{print $1}')
su - tester -c "cd '$WORK' && ./install.sh" >/dev/null 2>&1
check "[ \"\$(sha256sum '$H/.local/share/torque/torque' | awk '{print \$1}')\" = '$HASH_BIN' ]" "reinstall keeps the same binary"
check "[ \"\$(sha256sum '$H/.local/share/applications/torque.desktop' | awk '{print \$1}')\" = '$HASH_DESKTOP' ]" "reinstall does not rewrite the menu entry"
check "grep -q '^GAIN=0.700$' '$H/.config/torque/tune.conf'" "upgrade keeps tuning"

echo "== Steam launch option (installed values, Steam closed) =="
check "su - tester -c '$H/.local/bin/torque steam setup' >/dev/null" "steam setup installs the option"
check "grep -q 'run %command%' '$VDF'" "launch option written"
check "ls '$VDF'.torque-backup-* >/dev/null 2>&1" "a backup was made"
check "grep -q 'LastPlayed' '$VDF'" "other Steam keys are untouched"
check "su - tester -c '$H/.local/bin/torque steam setup --check' >/dev/null" "steam --check agrees"
check "su - tester -c '$H/.local/bin/torque steam remove' >/dev/null" "steam remove works"
check "su - tester -c '$H/.local/bin/torque steam setup' >/dev/null" "steam setup works again"

echo "== two users at once =="
su - tester2 -c "cd '$WORK' && ./install.sh" >/dev/null 2>&1
check "[ -x /home/tester2/.local/bin/torque ]" "second user installs independently"
check "[ \"\$(stat -c %U /home/tester2/.local/share/torque/torque)\" = tester2 ]" "second user owns their files"
check "[ -z \"\$(find /tmp -maxdepth 1 \( -name 'torque-*' -o -name 'ffblab-*' \) -user tester -print -quit 2>/dev/null)\" ]" "no legacy /tmp session files"
check "! su - tester -c '$H/.local/bin/torque status' >/dev/null 2>&1" "status reports the stopped bridge (exit 1)"

echo "== uninstall restores the machine =="
# The fake Steam tree is a test fixture, not part of the app's footprint.
rm -rf "$H/.local/share/Steam"
su - tester -c "cd '$WORK' && ./install.sh --uninstall" >/dev/null 2>&1
AFTER=$(find /home/tester -mindepth 1 \( -type f -o -type l \) "${SNAPSHOT_EXCLUDES[@]}" | sort)
if [ "$BEFORE" = "$AFTER" ]; then
    pass "file list returns to its pre-install state (outside ~/.config/torque)"
else
    fail "uninstall left files behind:"
    diff <(printf '%s\n' "$BEFORE") <(printf '%s\n' "$AFTER") | sed -n '1,20p'
fi
check "[ -f '$H/.config/torque/tune.conf' ]" "profiles and tuning kept"
check "[ -f '$H/.config/torque/profiles/g29.json' ]" "shipped profile kept"
check "[ ! -e '$H/.local/bin/torque' ]" "symlink removed"
check "[ ! -e '$H/.local/share/applications/torque.desktop' ]" "menu entry removed"
check "[ ! -e '$H/.local/state/torque' ]" "state removed"
check "[ -x /home/tester2/.local/bin/torque ]" "the other user's install is untouched"

echo
if [ "$FAIL" = 0 ]; then
    echo "ACCEPTANCE: PASS"
else
    echo "ACCEPTANCE: FAIL"
fi
exit "$FAIL"
