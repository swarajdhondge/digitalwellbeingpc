#!/bin/sh
# Builds the package of the full install.
# Usage: sh build.sh <folder with the release programs> <output folder> [version]
#   The folder has pulse-service, pulse-helper and, when built, pulse-shell and pulse (the command line).
# Signing: PULSE_SIGN_IDENTITY (a Developer ID Application identity) signs the programs; with none, an ad-hoc signature
# (`-`) is used, which is enough for a test setup and nothing else. The helper is always signed with the identifier that
# the service asks for (`com.digitalwellbeingpc.pulse.helper`, crates/pulse-service/src/peer.rs). PULSE_PKG_IDENTITY (a Developer ID
# Installer identity) signs the package; with none it stays unsigned.
set -eu
BIN="$1"; OUT="$2"; VERSION="${3:-3.0.0}"
HERE="$(cd "$(dirname "$0")" && pwd)"
ID="${PULSE_SIGN_IDENTITY:--}"
ROOT="$OUT/root"
APP="$ROOT/Applications/Pulse.app"
mkdir -p "$OUT"
[ ! -e "$ROOT" ] || { echo "$OUT is not empty: use a new output folder" >&2; exit 1; }
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
for p in pulse-app pulse-service pulse-helper pulse-shell pulse; do
    [ -f "$BIN/$p" ] && cp "$BIN/$p" "$APP/Contents/MacOS/$p"
done
# The bundle starts `pulse-app` (a click on Pulse.app must not start a user-mode service beside the PC's service).
[ -f "$APP/Contents/MacOS/pulse-app" ] && [ -f "$APP/Contents/MacOS/pulse-service" ] && [ -f "$APP/Contents/MacOS/pulse-helper" ] || { echo "pulse-app, pulse-service and pulse-helper are needed in $BIN" >&2; exit 1; }
sed "s/@VERSION@/$VERSION/g" "$HERE/Info.plist" > "$APP/Contents/Info.plist"
cp "$HERE/com.digitalwellbeingpc.pulse.service.plist" "$HERE/com.digitalwellbeingpc.pulse.helper.plist" "$APP/Contents/Resources/"
for p in "$APP/Contents/MacOS/"*; do
    name="$(basename "$p")"
    ident="com.digitalwellbeingpc.pulse.${name#pulse-}"
    [ "$name" = pulse ] && ident=com.digitalwellbeingpc.pulse.cli
    codesign --force --sign "$ID" --identifier "$ident" --timestamp=none "$p"
done
codesign --force --sign "$ID" --identifier com.digitalwellbeingpc.pulse --timestamp=none "$APP"
# The installed version, read by the service and by the update step: `pulse_update::version::installed_version` looks for `sq.version`
# in the folder of the program. Written after the signing: it is not a program, and the update step replaces it with the files of a new package.
printf '<package><metadata><version>%s</version></metadata></package>\n' "$VERSION" > "$APP/Contents/MacOS/sq.version"
cp -R "$HERE/scripts" "$OUT/scripts"
SIGN=""
[ -n "${PULSE_PKG_IDENTITY:-}" ] && SIGN="--sign $PULSE_PKG_IDENTITY"
# shellcheck disable=SC2086
pkgbuild --root "$ROOT" --scripts "$OUT/scripts" --identifier com.digitalwellbeingpc.pulse.full --version "$VERSION" \
    --install-location / $SIGN "$OUT/Pulse-full.pkg"
echo "built $OUT/Pulse-full.pkg"
