#!/bin/sh
# Build the deb. Tool: dpkg-deb (part of dpkg, in every Debian and Ubuntu).
# Usage: build-deb.sh <folder with the built programs> <output folder>
# The package needs only libraries that the system ships: the web view and GTK (the shell is the Tauri shell).
set -eu
BIN="$1"
OUT="$2"
HERE="$(cd "$(dirname "$0")" && pwd)"
VERSION="${PULSE_PACKAGE_VERSION:-3.0.0}"
ARCH="$(dpkg --print-architecture)"
W="$OUT/deb-work"
mkdir -p "$OUT"
rm -rf "$W"
sh "$HERE/stage.sh" "$BIN" "$W" "$VERSION"
mkdir -p "$W/DEBIAN"
SIZE="$(du -sk "$W" | cut -f1)"
cat > "$W/DEBIAN/control" <<CTL
Package: pulse
Version: $VERSION
Architecture: $ARCH
Maintainer: Pulse <support@digitalwellbeingpc.com>
Section: utils
Priority: optional
Installed-Size: $SIZE
Depends: libwebkit2gtk-4.1-0, libgtk-3-0
Description: Pulse, screen time and focus
 Installed with sudo, runs in user mode. The programs are in /opt/pulse.
CTL
install -m 0755 "$HERE/postinst" "$W/DEBIAN/postinst"
install -m 0755 "$HERE/prerm" "$W/DEBIAN/prerm"
install -m 0755 "$HERE/postrm-deb" "$W/DEBIAN/postrm"
dpkg-deb --root-owner-group --build "$W" "$OUT/pulse_${VERSION}_${ARCH}.deb"
