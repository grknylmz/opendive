#!/usr/bin/env bash
# Builds, notarizes and packs OpenDive for other Macs. Needs an Apple Developer account:
#
#   xcrun notarytool store-credentials opendive      (once; asks for your Apple ID)
#   OPENDIVE_SIGN_ID="Developer ID Application: Name (TEAMID)" scripts/release.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"; cd "$ROOT"
if [ -z "${OPENDIVE_SIGN_ID:-}" ]; then
  echo "Set OPENDIVE_SIGN_ID to your Developer ID Application certificate. Without one macOS blocks the app on other Macs." >&2
  exit 1
fi
PROFILE="${OPENDIVE_NOTARY_PROFILE:-opendive}"
bash scripts/build.sh
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' core/Cargo.toml | head -1)"
ZIP="dist/OpenDive-$VERSION.zip"
rm -f "$ZIP"; ditto -c -k --keepParent dist/OpenDive.app "$ZIP"
xcrun notarytool submit "$ZIP" --keychain-profile "$PROFILE" --wait
xcrun stapler staple dist/OpenDive.app
spctl --assess --type execute -v dist/OpenDive.app
# Packed again, now with the ticket inside.
rm -f "$ZIP"; ditto -c -k --keepParent dist/OpenDive.app "$ZIP"
shasum -a 256 "$ZIP"
