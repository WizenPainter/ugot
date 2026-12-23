#!/bin/bash
# Gives GitHub what it needs to sign and notarize Ugot. Run it in Terminal: packaging/ci-secrets.sh DeveloperID.p12
# What you type goes straight to GitHub's encrypted secrets. It is not shown and not saved here.
set -euo pipefail
REPO=WizenPainter/ugot; P12=${1:?"Which .p12 file? Keychain Access > My Certificates > Developer ID Application > Export"}
[ -f "$P12" ] || { echo "$P12 is not there"; exit 1; }
gh auth status >/dev/null
read -rsp "Password you gave the .p12: " PASS; echo
# Reads only the certificate, to notice a wrong password or file now and not in twenty minutes.
export PASS
SUBJECT=$( { openssl pkcs12 -in "$P12" -clcerts -nokeys -passin env:PASS 2>/dev/null || openssl pkcs12 -legacy -in "$P12" -clcerts -nokeys -passin env:PASS 2>/dev/null || true; } | openssl x509 -noout -subject 2>/dev/null || true)
case "$SUBJECT" in *"Developer ID Application"*) ;; *) echo "Wrong password, or no Developer ID Application certificate in it"; exit 1;; esac
TEAM=$(echo "$SUBJECT" | sed -E 's/.*OU ?= ?([A-Z0-9]{10}).*/\1/')
read -rp "Apple ID (email): " ID
read -rsp "App-specific password (account.apple.com > Sign-In and Security): " APP; echo
[ -n "$ID" ] && [ -n "$APP" ] || { echo "Both are needed"; exit 1; }
export APP; echo "Asking Apple..."
xcrun notarytool history --apple-id "$ID" --team-id "$TEAM" --password "$APP" >/dev/null || { echo "Apple refused this Apple ID or password. Nothing was saved."; exit 1; }
base64 -i "$P12" | gh secret set MACOS_CERT_P12_BASE64 -R $REPO
printf %s "$PASS" | gh secret set MACOS_CERT_PASSWORD -R $REPO
printf %s "$ID" | gh secret set APPLE_ID -R $REPO
printf %s "$APP" | gh secret set APPLE_APP_PASSWORD -R $REPO
printf %s "$TEAM" | gh secret set APPLE_TEAM_ID -R $REPO
gh variable set RELEASE_HERE -R $REPO --body true
echo "Done. You can delete $P12 now."
