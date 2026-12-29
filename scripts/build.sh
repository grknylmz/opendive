#!/usr/bin/env bash
# Builds dist/OpenDive.app.
#
#   scripts/build.sh            signed with a local development certificate
#   OPENDIVE_SIGN_ID="Developer ID Application: … (TEAMID)" scripts/build.sh
#                               signed for release, ready for scripts/release.sh
#
# A stable certificate matters: macOS ties the Accessibility permission to it, and Core only
# starts for an OpenDive signed with the same one.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"; cd "$ROOT"
. scripts/sdk.sh
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' core/Cargo.toml | head -1)"
bash scripts/fetch-llama.sh

ARGS=(--force)
if [ -n "${OPENDIVE_SIGN_ID:-}" ]; then
  ID="$OPENDIVE_SIGN_ID"
  TEAM="$(sed -n 's/.*(\([A-Z0-9]*\)).*/\1/p' <<<"$ID")"
  ARGS+=(--options runtime --timestamp)
  REQ="identifier \"app.opendive.OpenDive\" and anchor apple generic and certificate leaf[subject.OU] = \"$TEAM\""
else
  ID="OpenDive Dev"
  DEV="$HOME/Library/Application Support/OpenDive Dev Signing"; KC="$DEV/signing.keychain-db"; PW=opendive-dev
  if [ ! -f "$KC" ]; then
    mkdir -p "$DEV"; T="$(mktemp -d)"
    printf '[req]\ndistinguished_name=dn\nx509_extensions=v3\nprompt=no\n[dn]\nCN=OpenDive Dev\n[v3]\nbasicConstraints=critical,CA:false\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=critical,codeSigning\n' > "$T/c.cnf"
    openssl req -x509 -newkey rsa:2048 -keyout "$T/k.pem" -out "$DEV/cert.pem" -days 3650 -nodes -config "$T/c.cnf" >/dev/null 2>&1
    openssl pkcs12 -export -out "$T/i.p12" -inkey "$T/k.pem" -in "$DEV/cert.pem" -passout pass:p12 >/dev/null 2>&1
    security create-keychain -p "$PW" "$KC"; security set-keychain-settings "$KC"; security unlock-keychain -p "$PW" "$KC"
    security import "$T/i.p12" -k "$KC" -P p12 -T /usr/bin/codesign >/dev/null
    security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$PW" "$KC" >/dev/null
    rm -rf "$T"
  fi
  security unlock-keychain -p "$PW" "$KC"
  ARGS+=(--options runtime --keychain "$KC")
  LEAF="$(openssl x509 -in "$DEV/cert.pem" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g')"
  REQ="identifier \"app.opendive.OpenDive\" and certificate leaf = H\"$LEAF\""
fi

OPENDIVE_PARENT_REQUIREMENT="$REQ" cargo build --release --target-dir target/app -p opendive-core
swift build -c release --package-path app

APP=dist/OpenDive.app; CORE="$APP/Contents/Helpers/OpenDive Core.app"
rm -rf "$APP"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$CORE/Contents/MacOS" "$CORE/Contents/Resources/llama"
cp "$(swift build -c release --package-path app --show-bin-path)/OpenDive" "$APP/Contents/MacOS/OpenDive"
cp target/app/release/opendive-core "$CORE/Contents/MacOS/opendive-core"
# llama-server and the libraries it loads, not the other tools' libraries.
cp -P vendor/llama/llama-server vendor/llama/libggml*.dylib vendor/llama/libllama.*dylib vendor/llama/libllama-common*.dylib vendor/llama/libllama-server-impl.dylib vendor/llama/libmtmd*.dylib "$CORE/Contents/Resources/llama/"
cp LICENSE THIRD-PARTY.md "$APP/Contents/Resources/"
[ -f assets/AppIcon.icns ] || bash scripts/icon.sh
cp assets/AppIcon.icns "$APP/Contents/Resources/"; cp assets/AppIcon.icns "$CORE/Contents/Resources/"

plist() { # path id name executable extra
cat > "$1" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$2</string>
<key>CFBundleName</key><string>$3</string>
<key>CFBundleDisplayName</key><string>$3</string>
<key>CFBundleExecutable</key><string>$4</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$VERSION</string>
<key>CFBundleVersion</key><string>$VERSION</string>
<key>LSMinimumSystemVersion</key><string>26.0</string>
<key>LSUIElement</key><true/>
$5
</dict></plist>
P
}
plist "$APP/Contents/Info.plist" app.opendive.OpenDive OpenDive OpenDive '<key>NSMicrophoneUsageDescription</key><string>So you can speak your requests. Your voice is turned into text on this Mac.</string>'
plist "$CORE/Contents/Info.plist" app.opendive.core "OpenDive Core" opendive-core ''

T="$(mktemp -d)"
printf '<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>com.apple.security.device.audio-input</key><true/></dict></plist>' > "$T/app.ent"
# A development certificate has no team, so its libraries cannot pass library validation.
printf '<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>com.apple.security.cs.disable-library-validation</key><true/></dict></plist>' > "$T/dev.ent"
L="$CORE/Contents/Resources/llama"
find "$L" -name '*.dylib' -type f -exec codesign "${ARGS[@]}" --sign "$ID" {} +
if [ -n "${OPENDIVE_SIGN_ID:-}" ]; then codesign "${ARGS[@]}" --sign "$ID" "$L/llama-server"; else codesign "${ARGS[@]}" --entitlements "$T/dev.ent" --sign "$ID" "$L/llama-server"; fi
codesign "${ARGS[@]}" --identifier app.opendive.core --sign "$ID" "$CORE"
codesign "${ARGS[@]}" --identifier app.opendive.OpenDive --entitlements "$T/app.ent" --sign "$ID" "$APP"
rm -rf "$T"
codesign --verify --deep --strict "$APP"
"$L/llama-server" --version >/dev/null 2>&1
echo "$ROOT/$APP ($VERSION)"
