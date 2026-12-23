#!/bin/sh
# Build Ugot.app in this folder. Signed with a local identity when there is
# one, because the Keychain ties saved passwords to the signature.
set -e
cd "$(dirname "$0")"
# Paths in the program name the source, not the home folder of whoever built it.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$PWD=ugot --remap-path-prefix=$HOME=home"
./check.sh build --release
# For downloads, also for Intel: rustup target add x86_64-apple-darwin --toolchain 1.100.1
[ -z "${UGOT_UNIVERSAL:-}" ] || ./check.sh build --release --target x86_64-apple-darwin
V=$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/'); T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
APP="$T/Ugot.app"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
if [ -n "${UGOT_UNIVERSAL:-}" ]; then lipo -create target/app/release/ugot target/app/x86_64-apple-darwin/release/ugot -output "$APP/Contents/MacOS/ugot"
else cp target/app/release/ugot "$APP/Contents/MacOS/ugot"; fi
mkdir "$T/Ugot.iconset"   # icon.png is icon.svg at 1024 pixels
for n in 16 32 128 256 512; do sips -z $n $n packaging/icon.png --out "$T/Ugot.iconset/icon_${n}x$n.png" >/dev/null; sips -z $((n*2)) $((n*2)) packaging/icon.png --out "$T/Ugot.iconset/icon_${n}x$n@2x.png" >/dev/null; done
iconutil -c icns "$T/Ugot.iconset" -o "$APP/Contents/Resources/Ugot.icns"
cat > "$APP/Contents/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>co.ugotmai.app</string><key>CFBundleName</key><string>Ugot</string>
<key>CFBundleExecutable</key><string>ugot</string><key>CFBundleIconFile</key><string>Ugot</string>
<key>CFBundlePackageType</key><string>APPL</string><key>CFBundleShortVersionString</key><string>$V</string><key>CFBundleVersion</key><string>$V</string>
<key>LSMinimumSystemVersion</key><string>13.0</string><key>NSHighResolutionCapable</key><true/><key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
<key>CFBundleURLTypes</key><array><dict><key>CFBundleURLName</key><string>Email address</string><key>CFBundleTypeRole</key><string>Editor</string><key>CFBundleURLSchemes</key><array><string>mailto</string></array></dict></array>
</dict></plist>
P
# The one for downloads first: with another one macOS asks again for every saved password.
IDS=$(security find-identity -v -p codesigning)
ID=$(echo "$IDS" | awk '/Developer ID Application/{print $2; exit}'); ID=${ID:-$(echo "$IDS" | awk '/Apple Development/{print $2; exit}')}
codesign --force --options runtime --sign "${ID:--}" "$APP"
codesign --verify --strict "$APP"
# Swap only a finished build in, so an open copy keeps working until it is restarted.
rm -rf Ugot.app; mv "$APP" Ugot.app; echo "Built Ugot.app $V"
