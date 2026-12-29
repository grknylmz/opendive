#!/usr/bin/env bash
# Builds the test app (fixtures/form) and prints its path.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/sdk.sh"
APP="$ROOT/target/fixture/OpenDive Fixture.app"
mkdir -p "$APP/Contents/MacOS"
swiftc -O -swift-version 5 "$ROOT/fixtures/form/main.swift" -o "$APP/Contents/MacOS/Fixture" 2>&1 | grep "error:" >&2 || true
cat > "$APP/Contents/Info.plist" <<'P'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>app.opendive.fixture</string>
<key>CFBundleName</key><string>OpenDive Fixture</string>
<key>CFBundleExecutable</key><string>Fixture</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
P
codesign --force --sign - "$APP" >/dev/null 2>&1
swiftc -O "$ROOT/fixtures/input/main.swift" -o "$ROOT/target/fixture/input"
echo "$APP"
