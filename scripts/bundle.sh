#!/usr/bin/env bash
# Builds dist/BetterLetter.app: the release binary as Contents/MacOS/BetterLetter, the icon from Icon/AppIcon.icon, and from macos/
# what the system has to know of the app: mail links, the files it opens, why it asks for contacts.
# Signs with BETTERLETTER_SIGN_IDENTITY ("Developer ID Application: ...") and the hardened runtime notarization needs; ad hoc
# without it, and then the keychain asks again after every build whether the app may read its own passwords.
set -euo pipefail
cd "$(dirname "$0")/.."

plist() { /usr/libexec/PlistBuddy -c "$2" "$1"; }

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=dist/BetterLetter.app
MACOSX_DEPLOYMENT_TARGET=$(plist macos/Info.plist "Print LSMinimumSystemVersion")
export MACOSX_DEPLOYMENT_TARGET

cargo build --release --locked
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/betterletter "$app/Contents/MacOS/BetterLetter"
cp -R macos/*.lproj "$app/Contents/Resources"
cp LICENSE "$app/Contents/Resources"

# actool writes nothing and exits 0 unless the icon is named after --app-icon, hence Icon/AppIcon.icon.
xcrun actool Icon/AppIcon.icon --compile "$app/Contents/Resources" --platform macosx \
    --minimum-deployment-target "$MACOSX_DEPLOYMENT_TARGET" --app-icon AppIcon \
    --output-partial-info-plist "$(mktemp)" --errors --warnings --output-format human-readable-text
[[ -f $app/Contents/Resources/Assets.car && -f $app/Contents/Resources/AppIcon.icns ]] || { echo "actool wrote no icon"; exit 1; }

cp macos/Info.plist "$app/Contents/Info.plist"
plist "$app/Contents/Info.plist" "Set CFBundleShortVersionString $version"
plist "$app/Contents/Info.plist" "Set CFBundleVersion $version"
plutil -lint "$app/Contents/Info.plist" "$app"/Contents/Resources/*.lproj/*.strings >/dev/null

identity=${BETTERLETTER_SIGN_IDENTITY:--}
timestamp=--timestamp
[ "$identity" = - ] && timestamp=--timestamp=none
codesign --force --options runtime --entitlements macos/BetterLetter.entitlements "$timestamp" --sign "$identity" "$app"
codesign --verify --deep --strict "$app"
echo "wrote $app"
