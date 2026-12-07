#!/bin/zsh
# Packages build/Recordify.app into build/Recordify-<version>.dmg with an Applications shortcut.
#
#   scripts/build-app.sh && scripts/make-dmg.sh
set -euo pipefail

cd "$(dirname "$0")/.."
APP="build/Recordify.app"
[[ -d "$APP" ]] || { echo "Missing $APP; run scripts/build-app.sh first" >&2; exit 1; }

VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")"
DMG="build/Recordify-$VERSION.dmg"
STAGE="build/dmg-stage"

rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"

hdiutil create -volname "Recordify $VERSION" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$DMG"
rm -rf "$STAGE"
hdiutil verify "$DMG"
echo "Created $DMG"
