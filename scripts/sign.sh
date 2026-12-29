#!/usr/bin/env bash
# Signs dist/BetterLetter.app; with a profile of notarytool Apple checks it too, and dist/BetterLetter.zip is made for the
# release. scripts/bundle.sh calls it. By itself it signs a bundle that another computer built.
#
# BETTERLETTER_SIGN_IDENTITY   "Developer ID Application: ..."; ad hoc without it, and then the keychain asks again after
#                              every build whether the app may read its own passwords.
#                              Its SHA-1 (security find-identity -v -p codesigning) where several have the same name.
# BETTERLETTER_NOTARY_PROFILE  Once: xcrun notarytool store-credentials <profile> --apple-id <id> --team-id <team>
set -euo pipefail
cd "$(dirname "$0")/.."

app=dist/BetterLetter.app
identity=${BETTERLETTER_SIGN_IDENTITY:--}
profile=${BETTERLETTER_NOTARY_PROFILE:-}
if [ -n "$profile" ] && [ "$identity" = - ]; then
    echo "notarization needs BETTERLETTER_SIGN_IDENTITY" >&2
    exit 2
fi

timestamp=--timestamp
[ "$identity" = - ] && timestamp=--timestamp=none
codesign --force --options runtime --entitlements macos/BetterLetter.entitlements "$timestamp" --sign "$identity" "$app"
codesign --verify --deep --strict "$app"
echo "signed $app"

[ -n "$profile" ] || exit 0
zip=dist/BetterLetter.zip
rm -f "$zip"
ditto -c -k --keepParent "$app" "$zip"
xcrun notarytool submit "$zip" --keychain-profile "$profile" --wait
xcrun stapler staple "$app"
spctl --assess --type execute -vv "$app"
# Again, so that the ticket goes along and the app opens offline.
rm "$zip"
ditto -c -k --keepParent "$app" "$zip"
echo "wrote $zip"
