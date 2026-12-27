#!/bin/bash
# Publish the version in Cargo.toml from this Mac, with notes/VERSION.md. Only for when GitHub cannot: the usual way is a
# tag, see .github/workflows/release.yml, which also proves which source a download was made from.
# Needs a Developer ID, UGOT_NOTARY_PROFILE (see make_dmg.sh) and `gh auth login`. Every copy of Ugot offers its user
# this version within a day, so it must be tested. The name Ugot.dmg stays: the website and the updater use it.
set -euo pipefail
cd "$(dirname "$0")"
REPO=WizenPainter/ugot; : "${UGOT_NOTARY_PROFILE:?}"
V=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/'); NOTES="notes/$V.md"
[ -s "$NOTES" ] || { echo "$NOTES is empty"; exit 1; }
[ -z "$(git status --porcelain)" ] || { echo "Commit first"; exit 1; }
git fetch -q origin main; [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || { echo "Push first"; exit 1; }
! gh release view "v$V" -R $REPO >/dev/null 2>&1 || { echo "$V is already out: raise the version in Cargo.toml"; exit 1; }
UGOT_TRIAL= UGOT_UNIVERSAL=1 ./make_app.sh
[ "$(lipo -archs Ugot.app/Contents/MacOS/ugot | wc -w | tr -d ' ')" = 2 ] || { echo "Not for both kinds of Mac"; exit 1; }
./make_dmg.sh
xcrun stapler validate -q "Ugot-$V.dmg"; spctl -a -t open --context context:primary-signature "Ugot-$V.dmg"
cp "Ugot-$V.dmg" Ugot.dmg
gh release create "v$V" Ugot.dmg "Ugot-$V.dmg" -R $REPO --target "$(git rev-parse HEAD)" --title "Ugot $V" --notes-file "$NOTES" --latest
