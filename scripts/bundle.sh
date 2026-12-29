#!/usr/bin/env bash
# Builds dist/BetterLetter.app: the release binary, the icon from Icon/AppIcon.icon, and from macos/ what the system has
# to know of the app: mail links, the files it opens, why it asks for contacts.
#
# BETTERLETTER_SIGN_IDENTITY   "Developer ID Application: ..."; ad hoc without it, and then the keychain asks again after
#                              every build whether the app may read its own passwords.
#                              Its SHA-1 (security find-identity -v -p codesigning) where several have the same name.
# BETTERLETTER_NOTARY_PROFILE  a profile of notarytool; with it Apple checks the app, and dist/BetterLetter.zip is made
#                              for the release. Once: xcrun notarytool store-credentials <profile> --apple-id <id> --team-id <team>
# Read by the build itself: BETTERLETTER_GOOGLE_CLIENT_ID, BETTERLETTER_GOOGLE_CLIENT_SECRET,
# BETTERLETTER_MICROSOFT_CLIENT_ID and BETTERLETTER_REPORTS, the address error reports are written to.
set -euo pipefail
cd "$(dirname "$0")/.."

plist() { /usr/libexec/PlistBuddy -c "$2" "$1"; }

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=dist/BetterLetter.app
identity=${BETTERLETTER_SIGN_IDENTITY:--}
profile=${BETTERLETTER_NOTARY_PROFILE:-}
if [ -n "$profile" ] && [ "$identity" = - ]; then
    echo "notarization needs BETTERLETTER_SIGN_IDENTITY" >&2
    exit 2
fi
MACOSX_DEPLOYMENT_TARGET=$(plist macos/Info.plist "Print LSMinimumSystemVersion")
export MACOSX_DEPLOYMENT_TARGET
# A panic names its source file, and the folders of whoever built the app would go along.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=~ --remap-path-prefix=$(pwd -P)=betterletter"

cargo build --release --locked
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/betterletter "$app/Contents/MacOS/BetterLetter"
cp -R macos/*.lproj "$app/Contents/Resources"
cp LICENSE "$app/Contents/Resources"
scripts/licenses.py > "$app/Contents/Resources/Licenses.txt"

# actool writes nothing and exits 0 unless the icon is named after --app-icon, hence Icon/AppIcon.icon.
xcrun actool Icon/AppIcon.icon --compile "$app/Contents/Resources" --platform macosx \
    --minimum-deployment-target "$MACOSX_DEPLOYMENT_TARGET" --app-icon AppIcon \
    --output-partial-info-plist "$(mktemp)" --errors --warnings --output-format human-readable-text
[[ -f $app/Contents/Resources/Assets.car && -f $app/Contents/Resources/AppIcon.icns ]] || { echo "actool wrote no icon"; exit 1; }

cp macos/Info.plist "$app/Contents/Info.plist"
plist "$app/Contents/Info.plist" "Set CFBundleShortVersionString $version"
plist "$app/Contents/Info.plist" "Set CFBundleVersion $version"
plutil -lint "$app/Contents/Info.plist" "$app"/Contents/Resources/*.lproj/*.strings >/dev/null

timestamp=--timestamp
[ "$identity" = - ] && timestamp=--timestamp=none
codesign --force --options runtime --entitlements macos/BetterLetter.entitlements "$timestamp" --sign "$identity" "$app"
codesign --verify --deep --strict "$app"
echo "wrote $app"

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
