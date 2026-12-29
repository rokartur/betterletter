#!/usr/bin/env bash
# Builds dist/BetterLetter.app: the release binary, the icon from Icon/AppIcon.icon, and from macos/ what the system has
# to know of the app: mail links, the files it opens, why it asks for contacts.
#
# scripts/sign.sh signs it, and names the variables for that.
# Read by the build itself: BETTERLETTER_GOOGLE_CLIENT_ID, BETTERLETTER_GOOGLE_CLIENT_SECRET,
# BETTERLETTER_MICROSOFT_CLIENT_ID and BETTERLETTER_REPORTS, the address error reports are written to.
set -euo pipefail
cd "$(dirname "$0")/.."

plist() { /usr/libexec/PlistBuddy -c "$2" "$1"; }

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=dist/BetterLetter.app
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
# The system compares this one, and knows a beta only as 0.2.0b1.
plist "$app/Contents/Info.plist" "Set CFBundleVersion ${version/-beta./b}"
plutil -lint "$app/Contents/Info.plist" "$app"/Contents/Resources/*.lproj/*.strings >/dev/null

echo "wrote $app"
scripts/sign.sh
