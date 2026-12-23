#!/bin/sh
# Shows a hostile message in WebKit and lists every request it manages to make.
set -e
cd "$(dirname "$0")/../../.."; T=$(mktemp -d); trap 'kill $SERVER 2>/dev/null; wait $SERVER 2>/dev/null || true; rm -rf "$T"' EXIT
swiftc crates/app/tests/webview.swift -o "$T/view"
python3 -u -m http.server 8931 --bind 127.0.0.1 --directory "$T" >"$T/log" 2>&1 & SERVER=$!
sleep 1
for mode in hidden shown; do
  [ $mode = shown ] && export UGOT_IMAGES=1
  UGOT_HOSTILE_PAGE="$T/page.html" ./check.sh test hostile_page >/dev/null 2>&1
  : >"$T/log"
  echo "== images $mode"; "$T/view" "$T/page.html" crates/app/src/page.js
  echo "requests: $(grep -aoE 'GET [^ ]+|POST [^ ]+' "$T/log" | sort -u | tr '\n' ' ')"
done
