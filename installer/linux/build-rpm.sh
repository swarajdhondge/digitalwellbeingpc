#!/bin/sh
# Build the rpm. Tool: rpmbuild (package `rpm`; it is added to the Linux build room image only, not to the product).
# Usage: build-rpm.sh <folder with the built programs> <output folder>
set -eu
BIN="$1"
OUT="$2"
HERE="$(cd "$(dirname "$0")" && pwd)"
VERSION="${PULSE_PACKAGE_VERSION:-3.0.0}"
W="$OUT/rpm-work"
mkdir -p "$OUT"
rm -rf "$W"
mkdir -p "$W/BUILD" "$W/RPMS" "$W/SPECS" "$W/stage"
sh "$HERE/stage.sh" "$BIN" "$W/stage" "$VERSION"
cp "$HERE/pulse.spec" "$W/SPECS/pulse.spec"
rpmbuild -bb --define "_topdir $W" --define "pulse_version $VERSION" --define "pulse_stage $W/stage" "$W/SPECS/pulse.spec"
find "$W/RPMS" -name '*.rpm' -exec cp {} "$OUT/" \;
