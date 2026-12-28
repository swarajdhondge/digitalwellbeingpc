#!/bin/sh
# Lay out the files of the package in a folder. Used by build-deb.sh and build-rpm.sh.
# Usage: stage.sh <folder with the built programs> <empty stage folder> <package version>
# The programs: pulse-app pulse-service pulse-helper pulse-shell pulse (a release build of the workspace).
set -eu
BIN="$1"
STAGE="$2"
VERSION="$3"
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
mkdir -p "$STAGE/opt/pulse" "$STAGE/usr/bin" "$STAGE/usr/share/applications" "$STAGE/usr/share/icons/hicolor/256x256/apps"
for p in pulse-app pulse-service pulse-helper pulse-shell pulse; do
    [ -f "$BIN/$p" ] || { echo "the program $p is not in $BIN" >&2; exit 1; }
    install -m 0755 "$BIN/$p" "$STAGE/opt/pulse/$p"
done
# The package version, one line: `pulse --version` reads it (crates/pulse-update/src/version.rs).
printf '%s\n' "$VERSION" > "$STAGE/opt/pulse/version"
chmod 0644 "$STAGE/opt/pulse/version"
install -m 0755 "$HERE/remove-data.sh" "$STAGE/opt/pulse/"
install -m 0755 "$HERE/pulse-restart" "$STAGE/opt/pulse/pulse-restart"
# The full version: the switch and the two units. `pulse-full on` copies the units from here (root owned).
install -m 0755 "$HERE/full/pulse-full" "$STAGE/opt/pulse/pulse-full"
install -m 0644 "$HERE/full/pulse.service" "$HERE/full/pulse-helper.service" "$STAGE/opt/pulse/"
ln -s /opt/pulse/pulse "$STAGE/usr/bin/pulse"
install -m 0644 "$HERE/pulse.desktop" "$STAGE/usr/share/applications/pulse.desktop"
install -m 0644 "$REPO/crates/pulse-shell/icons/icon.png" "$STAGE/usr/share/icons/hicolor/256x256/apps/pulse.png"
# The GNOME Shell add-on goes to the place the system reads add-ons from.
UUID="pulse@digitalwellbeingpc.com"
mkdir -p "$STAGE/usr/share/gnome-shell/extensions/$UUID"
install -m 0644 "$REPO/linux/gnome-extension/$UUID/"* "$STAGE/usr/share/gnome-shell/extensions/$UUID/"
