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
WHO=()
if [ -n "${UGOT_NOTARY_PROFILE:-}" ]; then WHO=(--keychain-profile "$UGOT_NOTARY_PROFILE")
elif [ -n "${APPLE_APP_PASSWORD:-}" ]; then WHO=(--apple-id "$APPLE_ID" --password "$APPLE_APP_PASSWORD" --team-id "$APPLE_TEAM_ID"); fi
# notarytool can hang for good before it has sent anything, so every step has a limit in seconds.
limit() { perl -e 'alarm shift; exec @ARGV or die "$ARGV[0]: $!\n"' "$@"; }
if [ ${#WHO[@]} -gt 0 ]; then
  SENT=""; FAST=()
  for n in 1 2 3; do
    echo "Sending to Apple, try $n, $(date -u +%H:%M:%S) UTC"
    limit 600 xcrun notarytool submit "$DMG" "${WHO[@]}" ${FAST[@]+"${FAST[@]}"} 2>&1 | tee "$T.log" && { SENT=$(awk '/^ *id: /{print $2; exit}' "$T.log"); [ -z "$SENT" ] || break; }
    FAST=(--no-s3-acceleration); sleep 10
  done
  rm -f "$T.log"
  [ -n "$SENT" ] || { echo "The disk image could not be sent to Apple"; exit 1; }
  echo "Sent, $(date -u +%H:%M:%S) UTC. Waiting for Apple's answer on $SENT"
  limit 2400 xcrun notarytool wait "$SENT" "${WHO[@]}" || { echo "No approval from Apple for $SENT"; limit 120 xcrun notarytool log "$SENT" "${WHO[@]}" || true; exit 1; }
  xcrun stapler staple "$DMG"
else echo "Not notarized: macOS will warn when it is opened"; fi
echo "Built $DMG"
