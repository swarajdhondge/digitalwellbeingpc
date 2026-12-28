#!/bin/sh
# Make the app bundle of the helper: the helper must run inside a bundle, or macOS would not show its alerts
#. Usage: make-helper-bundle.sh <pulse-helper program> <folder to put "Pulse Helper.app" in> [identity] [version]
#   identity  "-" (the default) signs ad hoc, with no certificate: this is what the test machines use. A real release is signed with the
#             Developer ID of the maintainer's Apple account, which is needed for a signed build (nothing here works around that).
# The layout:
#   Pulse Helper.app/Contents/Info.plist
#   Pulse Helper.app/Contents/MacOS/pulse-helper
# The service looks for this bundle next to its own program (`pulse-service`, `main.rs`), and the helper looks for the screen
# shell next to the bundle (`pulse-helper`, `shell.rs`).
set -eu
HELPER="${1:?usage: make-helper-bundle.sh <pulse-helper program> <folder> [identity] [version]}"
OUT="${2:?usage: make-helper-bundle.sh <pulse-helper program> <folder> [identity] [version]}"
IDENTITY="${3:--}"
VERSION="${4:-3.0.0}"
APP="$OUT/Pulse Helper.app"
mkdir -p "$APP/Contents/MacOS"
cp "$HELPER" "$APP/Contents/MacOS/pulse-helper"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleIdentifier</key>
	<string>com.digitalwellbeingpc.pulse.helper</string>
	<key>CFBundleName</key>
	<string>Pulse</string>
	<key>CFBundleDisplayName</key>
	<string>Pulse</string>
	<key>CFBundleExecutable</key>
	<string>pulse-helper</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$VERSION</string>
	<key>CFBundleVersion</key>
	<string>$VERSION</string>
	<key>LSMinimumSystemVersion</key>
	<string>13.0</string>
	<key>LSUIElement</key>
	<true/>
	<key>NSHighResolutionCapable</key>
	<true/>
</dict>
</plist>
PLIST
codesign --force --sign "$IDENTITY" --identifier com.digitalwellbeingpc.pulse.helper "$APP"
echo "made $APP (signed with: $IDENTITY)"
