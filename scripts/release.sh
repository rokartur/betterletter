#!/usr/bin/env bash
# Publishes dist/BetterLetter.zip as the GitHub release of the version in Cargo.toml, from where every BetterLetter on
# macOS takes its update, together with the packages for Linux that scripts/package-linux.sh made. A version with a suffix,
# such as 0.2.0-beta.1, goes only to those who want betas.
#
# Usage: scripts/release.sh <file with the notes, in Markdown>
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { echo "$1" >&2; exit 1; }
notes=${1:?the file with the notes}
[ -s "$notes" ] || fail "$notes has nothing in it"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
tag=v$version
zip=dist/BetterLetter.zip
packages=(dist/betterletter-"$version"-{x86_64,aarch64}.{deb,rpm})
for package in "${packages[@]}"; do [ -s "$package" ] || fail "$package is missing"; done

[ -z "$(git status --porcelain --untracked-files=no)" ] || fail "there are changes that are not committed"
git fetch --quiet --tags origin main
commit=$(git rev-parse HEAD)
git merge-base --is-ancestor "$commit" origin/main || fail "$commit is not on main"
git rev-parse --quiet --verify "refs/tags/$tag" >/dev/null && fail "$tag is out already: raise the version in Cargo.toml"

# What the app will ask of it, before anyone gets it.
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
ditto -x -k "$zip" "$folder"
app=$folder/BetterLetter.app
requirement=$(sed -n 's/^const REQUIREMENT: &str = "\(.*\)";$/\1/p' src/update.rs | sed 's/\\"/"/g')
[ -n "$requirement" ] || fail "src/update.rs has no REQUIREMENT"
codesign --verify --deep --strict -R="$requirement" "$app" || fail "the app would refuse this signature"
xcrun stapler validate -q "$app" || fail "Apple has not checked $zip"
packed=$(plutil -extract CFBundleShortVersionString raw -o - "$app/Contents/Info.plist")
[ "$packed" = "$version" ] || fail "$zip holds $packed, not $version"

kind=--latest
[[ $version == *-* ]] && kind=--prerelease
gh release create "$tag" "$zip" "${packages[@]}" --target "$commit" --title "BetterLetter $version" --notes-file "$notes" "$kind"
