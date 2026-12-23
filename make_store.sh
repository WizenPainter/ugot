#!/bin/bash
# Build Ugot for the Mac App Store, in target/store/Ugot.app: in Apple's sandbox, without the updater and the scripts.
#   ./make_store.sh          with "Apple Distribution" and UGOT_PROFILE=file.provisionprofile it also makes Ugot.pkg to upload
#   ./make_store.sh trial    in target/store/Trial, to try on this Mac: under a name of its own, so it never meets the real Ugot
set -euo pipefail
cd "$(dirname "$0")"; ROOT=$PWD; OUT=$ROOT/target/store; W=$OUT/src; TRIAL=${1:-}; mkdir -p "$OUT"
V=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$W=ugot --remap-path-prefix=$HOME=home" CARGO_TARGET_DIR=$OUT/build
# A copy, because the replaced toolkit package changes Cargo.lock.
rsync -a --delete --exclude /target --exclude /.git --exclude '*.app' --exclude '*.dmg' --exclude /site --exclude /toolkit ./ "$W/"
cargo +1.100.1 fetch --locked --manifest-path "$W/Cargo.toml" -q
python3 -I packaging/store_toolkit.py "$W"
FEATURES=store; KIND=(--release); DIR=release
[ -z "$TRIAL" ] || { FEATURES=store,driver; KIND=(); DIR=debug; }
build() { (cd "$W" && cargo +1.100.1 build -p ugot -j 5 --features $FEATURES ${KIND[@]+"${KIND[@]}"} "$@"); }
A=$OUT/Ugot.app; [ -z "$TRIAL" ] || A=$OUT/Trial/Ugot.app; rm -rf "$A"; mkdir -p "$A/Contents/MacOS" "$A/Contents/Resources"
build
if [ -n "${UGOT_UNIVERSAL:-}" ]; then build --target x86_64-apple-darwin; lipo -create "$CARGO_TARGET_DIR/$DIR/ugot" "$CARGO_TARGET_DIR/x86_64-apple-darwin/$DIR/ugot" -output "$A/Contents/MacOS/ugot"
else cp "$CARGO_TARGET_DIR/$DIR/ugot" "$A/Contents/MacOS/ugot"; fi
# Apple refuses apps that use its private functions. A toolkit update could bring new ones.
if [ -z "$TRIAL" ] && strings -a "$A/Contents/MacOS/ugot" | grep -E '_opaqueRectForWindow|_windowRestorationOptions|_zoomFill|_windowResizeNorth|qlmanage|releases/latest|claude mcp add'; then echo "These must not be in the store version"; exit 1; fi
cp packaging/PrivacyInfo.xcprivacy "$A/Contents/Resources/"
./packaging/icon.sh "$A/Contents/Resources/Ugot.icns"
ID=co.ugotmai.app; [ -z "$TRIAL" ] || ID=co.ugotmai.app.trial
./packaging/info.sh "$V" "$ID" > "$A/Contents/Info.plist"
E=$OUT/sandbox.entitlements; cp packaging/store.entitlements "$E"
IDS=$(security find-identity -v -p codesigning)
if [ -n "$TRIAL" ]; then
  codesign --force --options runtime --entitlements "$E" --sign - "$A"; echo "Built the trial $A"; exit 0
fi
SIGN=$(echo "$IDS" | awk '/Apple Distribution|3rd Party Mac Developer Application/{print $2; exit}')
if [ -z "$SIGN" ] || [ -z "${UGOT_PROFILE:-}" ]; then
  codesign --force --options runtime --entitlements "$E" --sign - "$A"
  echo "Built $A. To upload it, an Apple Distribution certificate and UGOT_PROFILE are needed."; exit 0
fi
cp "$UGOT_PROFILE" "$A/Contents/embedded.provisionprofile"; xattr -c "$A/Contents/embedded.provisionprofile"
TEAM=$(security cms -D -i "$UGOT_PROFILE" | plutil -extract TeamIdentifier.0 raw -)
plutil -insert com\\.apple\\.application-identifier -string "$TEAM.$ID" "$E"; plutil -insert com\\.apple\\.developer\\.team-identifier -string "$TEAM" "$E"
codesign --force --options runtime --timestamp --entitlements "$E" --sign "$SIGN" "$A"; codesign --verify --deep --strict "$A"
INSTALLER=$(security find-identity -v | sed -nE 's/.*"((3rd Party Mac Developer Installer|Mac Installer Distribution)[^"]*)".*/\1/p' | head -1)
[ -n "$INSTALLER" ] || { echo "A Mac Installer Distribution certificate is needed for the package"; exit 1; }
productbuild --component "$A" /Applications --sign "$INSTALLER" "$OUT/Ugot-$V.pkg"; echo "Built $OUT/Ugot-$V.pkg. Upload it with Transporter."
