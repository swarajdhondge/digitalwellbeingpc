#!/bin/sh
#: pack the Store package of the light version with `makemsix`. Runs INSIDE a macOS test machine (a fresh clone of pulse-mac-build), never on the host.
# Nothing is sent to any Store. The package has the REAL identity of the 2.x Store listing (name and publisher), so the Store treats 3.0 as an update of it.
#
# Usage: sh pack.sh <stage-dir> <out-dir> <version> [<old-2x>]
#   <stage-dir>  the release programs, built with `--features pulse-service/store`: pulse-app.exe pulse-service.exe pulse-helper.exe pulse-shell.exe pulse.exe
#   <out-dir>    gets Pulse-<version>-x64.msix (UNSIGNED: the file for Partner Center, which the Store signs), pulse3-store-test.msix (the same package signed
#                with a TEST certificate whose subject is the real Publisher, for the Windows Sandbox only), test-cert.cer (public part only), AppxManifest.xml
#                and, with <old-2x>, pulse2-store-test.msix (version 2.6.0.0, same identity: the package that 3.0 installs over). <old-2x> is the real
#                2.6.0 Store package (Pulse-2.6.0-x64.msix of the 2.x repo, signed here with the test certificate), or an exe built from tag 2.6.0 (packed here)
#   <version>    three numbers, for example 3.0.0 (the package gets a fourth:.0)
# Needs makemsix (built from microsoft/msix-packaging, MIT; PULSE_MAKEMSIX or./tools/makemsix next to the test machine folder) and osslsigncode.
# The logos are the Pulse logos of the 2.x Store package (installer/store/Images, made from the master icon by the 2.x repo's generate-store-assets.ps1).
set -eu
STAGE="${1:?stage dir}"; OUT="${2:?out dir}"; VERSION="${3:?version}"; OLD="${4:-}"
HERE="$(cd "$(dirname "$0")" && pwd)"
MAKEMSIX="${PULSE_MAKEMSIX:-makemsix}"
NAME="${PULSE_STORE_NAME:-SwarajDhondge.DigitalWellbeingPC}"   # the 2.x identity name; the 2.6.0 test package must carry the same
PUB='CN=516C9AB9-2BCA-4787-9354-4A2FFCDBED01'   # the Publisher of the 2.x Store package (digital-wellbeing-app.Package/Package.appxmanifest)
WORK="$OUT/work"
mkdir -p "$OUT" "$WORK"

png_assets() {  # $1 = folder: the Pulse logos
  mkdir -p "$1/Images"
  cp "$HERE"/Images/*.png "$1/Images/"
}

manifest() {  # $1 = out file, $2 = version (4 numbers), $3 = main program
  sed -e "s|@NAME@|$NAME|" -e "s|@PUBLISHER@|$PUB|" -e "s|@VERSION@|$2|" -e "s|@PROGRAM@|$3|" "$HERE/AppxManifest.xml.in" > "$1"
}

# the certificate: made here, the private key stays in the work folder
if [ ! -f "$WORK/key.pem" ]; then
  openssl req -x509 -newkey rsa:3072 -nodes -keyout "$WORK/key.pem" -out "$WORK/cert.pem" -days 30 -subj "/CN=516C9AB9-2BCA-4787-9354-4A2FFCDBED01" \
    -addext "keyUsage=critical,digitalSignature" -addext "extendedKeyUsage=codeSigning" -addext "basicConstraints=critical,CA:false" >/dev/null 2>&1
fi
openssl x509 -in "$WORK/cert.pem" -outform der -out "$OUT/test-cert.cer"

sign() {  # $1 in, $2 out
  osslsigncode sign -certs "$WORK/cert.pem" -key "$WORK/key.pem" -n "Pulse test" -h sha256 -in "$1" -out "$2" >/dev/null
}

# the 3.0 package
R="$WORK/root3"; rm -rf "$R"; mkdir -p "$R"
for f in pulse-app.exe pulse-service.exe pulse-helper.exe pulse-shell.exe pulse.exe; do cp "$STAGE/$f" "$R/$f"; done
png_assets "$R"
manifest "$R/AppxManifest.xml" "$VERSION.0" pulse-app.exe
cp "$R/AppxManifest.xml" "$OUT/AppxManifest.xml"
sh "$HERE/check.sh" "$R/AppxManifest.xml"
"$MAKEMSIX" pack -d "$R" -p "$OUT/Pulse-$VERSION-x64.msix"
sign "$OUT/Pulse-$VERSION-x64.msix" "$OUT/pulse3-store-test.msix"

# the 2.6.0 test package: the same identity and publisher, the 2.x program as the main program
case "$OLD" in
  *.msix) sign "$OLD" "$OUT/pulse2-store-test.msix"; OLD="" ;;
esac
if [ -n "$OLD" ]; then
  R2="$WORK/root2"; rm -rf "$R2"; mkdir -p "$R2"
  cp "$OLD" "$R2/pulse2.exe"
  png_assets "$R2"
  sed -e "s|@NAME@|$NAME|" -e "s|@PUBLISHER@|$PUB|" -e 's|@VERSION@|2.6.0.0|' -e 's|@PROGRAM@|pulse2.exe|' "$HERE/AppxManifest.xml.in" \
    | python3 -c '
import re, sys
s = sys.stdin.read()
# the 2.x test package has the application and the capability only: no alias, startup task or activator
s = re.sub(r"<Extensions>.*?</Extensions>", "", s, flags=re.S)
sys.stdout.write(s)' > "$R2/AppxManifest.xml"
  "$MAKEMSIX" pack -d "$R2" -p "$WORK/pulse2.msix"
  sign "$WORK/pulse2.msix" "$OUT/pulse2-store-test.msix"
fi
ls -l "$OUT"
