#!/usr/bin/env bash
# Fetches the pinned llama.cpp build into vendor/llama (llama-server and its libraries).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VER=b13759
SHA=9cb644957c6151059fa6879d76b39dc96ba8cb5695d1bf3eaa411ce5a2f95f30
DEST="$ROOT/vendor/llama"
[ "$(cat "$DEST/.version" 2>/dev/null)" = "$VER" ] && exit 0
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
curl -fL --retry 3 -o "$TMP/l.tgz" "https://github.com/ggml-org/llama.cpp/releases/download/$VER/llama-$VER-bin-macos-arm64.tar.gz"
echo "$SHA  $TMP/l.tgz" | shasum -a 256 -c - >/dev/null
mkdir "$TMP/x"; tar -xzf "$TMP/l.tgz" -C "$TMP/x" --strip-components=1
rm -rf "$DEST"; mkdir -p "$DEST"
cp -P "$TMP"/x/llama-server "$TMP"/x/*.dylib "$DEST/"
cp "$TMP"/x/LICENSE* "$DEST/" 2>/dev/null || true
"$DEST/llama-server" --version >/dev/null 2>&1
echo "$VER" > "$DEST/.version"
