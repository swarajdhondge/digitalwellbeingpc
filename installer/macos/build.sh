#!/bin/sh
#: build Pulse.app (one bundle, Apple and Intel chips) as a Velopack package, and the disk image.
# Runs in a macOS test machine only (cargo, the.NET SDK and vpk are installed there, never on your own Mac).
# Usage: sh installer/macos/build.sh <version> <outdir> [dev]
#   <version>  the package version, for example 3.0.0
#   <outdir>   gets feed/ (releases.osx.json and the packages: the local update feed) and Pulse-<version>.dmg
#   dev        a development build: the test feed (PULSE_TEST_MODE + PULSE_TEST_UPDATE_FEED) and the uninstall choice of a test work
# Environment: VPK (the path of vpk, default `vpk`), DOTNET_ROOT, PULSE_UNIVERSAL=0 builds for this chip only (a quick run),
#   PULSE_KEEP_FEED=1 adds the package to the feed that is there (a second version for an update test).
# No signing certificate is used: the programs carry an ad-hoc signature (what a real Apple signature adds waits for).
set -eu
VERSION="${1:?version}"; OUT="${2:?outdir}"; DEV="${3:-}"
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
VPK="${VPK:-vpk}"
BUNDLE_ID="com.digitalwellbeingpc.pulse"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
STAGE="$OUT/stage"; FEED="$OUT/feed"
rm -rf "$STAGE" "$OUT/dmg-$VERSION" "$OUT/portable-$VERSION"
[ "${PULSE_KEEP_FEED:-0}" = 1 ] || rm -rf "$FEED"
mkdir -p "$STAGE" "$FEED"
FEATURES=""; [ "$DEV" = dev ] && FEATURES="--features pulse-service/dev-feed"
TARGETS="aarch64-apple-darwin x86_64-apple-darwin"
if [ "${PULSE_UNIVERSAL:-1}" = 0 ]; then
  if [ "$(uname -m)" = arm64 ]; then TARGETS="aarch64-apple-darwin"; else TARGETS="x86_64-apple-darwin"; fi
fi
cd "$REPO"
for t in $TARGETS; do
  rustup target list --installed | grep -qx "$t" || rustup target add "$t"
  # `pulse-service` holds the service and `pulse-app`; `pulse-cli` is the command `pulse`.
  cargo build --release --locked --target "$t" -p pulse-service -p pulse-helper -p pulse-shell -p pulse-cli $FEATURES
done
for p in pulse-app pulse-service pulse-helper pulse-shell pulse; do
  set --
  for t in $TARGETS; do set -- "$@" "$REPO/target/$t/release/$p"; done
  # The helper goes into its own signed bundle below (alerts need it); the plain program is not shipped.
  OUTP="$STAGE/$p"; [ "$p" = pulse-helper ] && OUTP="$OUT/pulse-helper.universal"
  if [ "$#" -gt 1 ]; then lipo -create "$@" -output "$OUTP"; else cp "$1" "$OUTP"; fi
done
# `Pulse Helper.app` sits next to `pulse-service` (Contents/MacOS of Pulse.app), where the service looks for it (pulse-service main.rs).
sh "$HERE/make-helper-bundle.sh" "$OUT/pulse-helper.universal" "$STAGE" - "$VERSION"
# The icon: Velopack wants an.icns. Made from the shell's png with the tools of macOS.
ICONSET="$OUT/Pulse.iconset"; rm -rf "$ICONSET"; mkdir -p "$ICONSET"
for s in 16 32 64 128 256 512; do sips -z $s $s "$REPO/crates/pulse-shell/icons/icon.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null; done
cp "$ICONSET/icon_32x32.png" "$ICONSET/icon_16x16@2x.png"; cp "$ICONSET/icon_64x64.png" "$ICONSET/icon_32x32@2x.png"
cp "$ICONSET/icon_256x256.png" "$ICONSET/icon_128x128@2x.png"; cp "$ICONSET/icon_512x512.png" "$ICONSET/icon_256x256@2x.png"
iconutil -c icns "$ICONSET" -o "$OUT/Pulse.icns"
# The pages are the same files as on Windows: they are inside pulse-shell (ui/), not copied or changed here.
"$VPK" "[osx]" --skip-updates -y pack -u DigitalWellbeingPC -v "$VERSION" -r osx-arm64 -p "$STAGE" -o "$FEED" --delta None \
  --mainExe pulse-app --packTitle Pulse --packAuthors "Pulse" --bundleId "$BUNDLE_ID" --icon "$OUT/Pulse.icns"
# The disk image: Pulse.app (the bundle that Velopack made, with UpdateMac inside) and a link to the Applications folder.
ZIP="$(ls "$FEED"/*Portable.zip | head -1)"
mkdir -p "$OUT/portable-$VERSION"
unzip -q -o "$ZIP" -d "$OUT/portable-$VERSION"
APP="$(find "$OUT/portable-$VERSION" -maxdepth 2 -name '*.app' -type d | head -1)"
[ -n "$APP" ] || { echo "no .app in $ZIP" >&2; exit 1; }
mkdir -p "$OUT/dmg-$VERSION"
cp -R "$APP" "$OUT/dmg-$VERSION/Pulse.app"
ln -s /Applications "$OUT/dmg-$VERSION/Applications"
rm -f "$OUT/Pulse-$VERSION.dmg"
hdiutil create -quiet -volname Pulse -srcfolder "$OUT/dmg-$VERSION" -format UDZO "$OUT/Pulse-$VERSION.dmg"
echo "built: $OUT/Pulse-$VERSION.dmg and $FEED"
