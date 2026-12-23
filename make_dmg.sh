#!/bin/bash
# Wrap Ugot.app in Ugot-VERSION.dmg, for a release. Run ./make_app.sh first.
# With a Developer ID and one of these, Apple notarizes it, so it opens without a warning:
#   UGOT_NOTARY_PROFILE                       a profile stored with `xcrun notarytool store-credentials`
#   APPLE_ID APPLE_APP_PASSWORD APPLE_TEAM_ID as in .github/workflows/release.yml
set -euo pipefail
cd "$(dirname "$0")"
[ -d Ugot.app ] || { echo "Run ./make_app.sh first"; exit 1; }
V=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/'); DMG="Ugot-$V.dmg"
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
cp -R Ugot.app "$T/"; ln -s /Applications "$T/Applications"
ID=$(security find-identity -v -p codesigning | awk '/Developer ID Application/{print $2; exit}')
[ -z "$ID" ] || codesign --force --options runtime --timestamp --sign "$ID" "$T/Ugot.app"
codesign --verify --strict "$T/Ugot.app"
# On GitHub's machines another program sometimes still reads the new volume, and hdiutil gives up at once.
for n in 1 2 3 4 5; do
  if hdiutil create -volname Ugot -srcfolder "$T" -ov -format UDZO "$DMG"; then break; fi
  [ $n -lt 5 ] || { echo "The disk image could not be made"; exit 1; }
  sleep $((n * 5))
done
[ -z "$ID" ] || codesign --timestamp --sign "$ID" "$DMG"
if [ -n "${UGOT_NOTARY_PROFILE:-}" ]; then xcrun notarytool submit "$DMG" --keychain-profile "$UGOT_NOTARY_PROFILE" --wait; xcrun stapler staple "$DMG"
elif [ -n "${APPLE_APP_PASSWORD:-}" ]; then xcrun notarytool submit "$DMG" --apple-id "$APPLE_ID" --password "$APPLE_APP_PASSWORD" --team-id "$APPLE_TEAM_ID" --wait; xcrun stapler staple "$DMG"
else echo "Not notarized: macOS will warn when it is opened"; fi
echo "Built $DMG"
