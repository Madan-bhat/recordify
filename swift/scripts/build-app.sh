#!/bin/zsh
# Builds Recordify.app (Apple Silicon) into ./build using only the Xcode Command Line Tools.
#
#   scripts/build-app.sh            # release build, ad-hoc signed
#   SIGN_IDENTITY="Recordify Dev" scripts/build-app.sh
#   VERSION=1.2.0 scripts/build-app.sh   # overrides CFBundleShortVersionString
#
# macOS ties Screen Recording and Microphone permission to the code signature. With ad-hoc
# signing (the default) every rebuild looks like a new app, so permission has to be granted
# again. Signing with a stable identity (any certificate in your keychain that can sign code)
# keeps permission across rebuilds.
set -euo pipefail

cd "$(dirname "$0")/.."
CONFIG="${CONFIG:-release}"
IDENTITY="${SIGN_IDENTITY:--}"
APP="build/Recordify.app"

swift build -c "$CONFIG" --product Recordify
BIN="$(swift build -c "$CONFIG" --show-bin-path)/Recordify"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/Recordify"
cp Sources/Recordify/Info.plist "$APP/Contents/Info.plist"
if [[ -n "${VERSION:-}" ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
fi
printf 'APPL????' > "$APP/Contents/PkgInfo"

codesign --force --sign "$IDENTITY" --identifier dev.recordify.Recordify "$APP"
codesign --verify --verbose=2 "$APP"
echo "Built $APP (signed with: $IDENTITY)"
