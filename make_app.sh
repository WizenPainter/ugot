#!/bin/sh
# Build Ugot.app in this folder. Signed with a local identity when there is
# one, because the Keychain ties saved passwords to the signature.
#   UGOT_TRIAL=1 ./make_app.sh   "Ugot Trial.app" instead, to run beside the installed Ugot: it has mail and passwords of its own.
set -e
cd "$(dirname "$0")"
NAME=Ugot PROGRAM=ugot TRIAL=
ID=co.ugotmai.app
if [ -n "${UGOT_TRIAL:-}" ]; then
  NAME="Ugot Trial" PROGRAM=ugot-trial TRIAL=1
  ID=co.ugotmai.trial
fi
# Paths in the program name the source, not the home folder of whoever built it.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$PWD=ugot --remap-path-prefix=$HOME=home"
./check.sh build --release ${TRIAL:+--features trial}
# For downloads, also for Intel: rustup target add x86_64-apple-darwin --toolchain 1.100.1
[ -z "${UGOT_UNIVERSAL:-}" ] || ./check.sh build --release --target x86_64-apple-darwin ${TRIAL:+--features trial}
V=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/'); T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
APP="$T/$NAME.app"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if [ -n "${UGOT_UNIVERSAL:-}" ]; then lipo -create target/app/release/ugot target/app/x86_64-apple-darwin/release/ugot -output "$APP/Contents/MacOS/$PROGRAM"
else cp target/app/release/ugot "$APP/Contents/MacOS/$PROGRAM"; fi
./packaging/icon.sh "$APP/Contents/Resources/Ugot.icns"
B=$(date -u +%Y%m%d.%H%M)
./packaging/info.sh "$V" "$ID" "$B" ${TRIAL:+"$NAME"} > "$APP/Contents/Info.plist"
# The one for downloads first: with another one macOS asks again for every saved password.
IDS=$(security find-identity -v -p codesigning)
SIGN=$(echo "$IDS" | awk '/Developer ID Application/{print $2; exit}'); SIGN=${SIGN:-$(echo "$IDS" | awk '/Apple Development/{print $2; exit}')}
codesign --force --options runtime --entitlements packaging/app.entitlements --sign "${SIGN:--}" "$APP"
codesign --verify --strict "$APP"
# Swap only a finished build in, so an open copy keeps working until it is restarted.
rm -rf "$NAME.app"; mv "$APP" "$NAME.app"; echo "Built $NAME.app $V, build $B"
