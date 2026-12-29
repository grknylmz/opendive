# Uses Xcode's SDK when the default one cannot be found.
if [ -z "${SDKROOT:-}" ]; then
  s="$(xcode-select -p)/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"
  [ -d "$s" ] && export SDKROOT="$s"
fi
true
