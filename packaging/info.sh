#!/bin/sh
# What macOS reads about the app: info.sh VERSION IDENTIFIER [BUILD] [NAME]
# With a name it is the trial: a program of its own, which does not offer itself for mail addresses.
# Two builds of one version differ in BUILD, the date and time in UTC. A Ugot that runs sees by it that a newer one was put in its place.
BUILD=${3:-$(date -u +%Y%m%d.%H%M)} NAME=${4:-Ugot} PROGRAM=ugot
MAIL='<key>CFBundleURLTypes</key><array><dict><key>CFBundleURLName</key><string>Email address</string><key>CFBundleTypeRole</key><string>Editor</string><key>CFBundleURLSchemes</key><array><string>mailto</string></array></dict></array>
'
[ -z "${4:-}" ] || { PROGRAM=ugot-trial; MAIL=; }
cat <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$2</string><key>CFBundleName</key><string>$NAME</string>
<key>CFBundleExecutable</key><string>$PROGRAM</string><key>CFBundleIconFile</key><string>Ugot</string>
<key>CFBundlePackageType</key><string>APPL</string><key>CFBundleShortVersionString</key><string>$1</string><key>CFBundleVersion</key><string>$BUILD</string>
<key>LSMinimumSystemVersion</key><string>13.0</string><key>NSHighResolutionCapable</key><true/><key>LSApplicationCategoryType</key><string>public.app-category.productivity</string>
<key>CFBundleDevelopmentRegion</key><string>en</string><key>CFBundleLocalizations</key><array>$(for l in en es-419 es pt-BR fr de it zh-Hans zh-Hant ja ko; do printf '<string>%s</string>' "$l"; done)</array>
$MAIL<key>NSCalendarsFullAccessUsageDescription</key><string>Ugot shows your calendars beside your mail and adds the events you write.</string>
<key>NSCalendarsUsageDescription</key><string>Ugot shows your calendars beside your mail and adds the events you write.</string>
</dict></plist>
P
