#!/bin/sh
# The icon in all sizes: icon.sh OUT.icns
set -e; cd "$(dirname "$0")/.."; T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
mkdir "$T/Ugot.iconset"   # icon.png is icon.svg at 1024 pixels
for n in 16 32 128 256 512; do sips -z $n $n packaging/icon.png --out "$T/Ugot.iconset/icon_${n}x$n.png" >/dev/null; sips -z $((n*2)) $((n*2)) packaging/icon.png --out "$T/Ugot.iconset/icon_${n}x$n@2x.png" >/dev/null; done
iconutil -c icns "$T/Ugot.iconset" -o "$1"
