#!/usr/bin/env bash
# Builds BetterLetter and puts it, its icon and its desktop entry under a prefix: ~/.local, or the one given.
#
#   scripts/install-linux.sh [prefix]
#
# DESTDIR goes before the prefix, for whoever makes a package. Read by the build itself: the same as in bundle.sh.
# Needs the headers of GTK 3, WebKitGTK 4.1 and xkbcommon: gtk3-devel webkit2gtk4.1-devel libxkbcommon-x11-devel on Fedora,
# libgtk-3-dev libwebkit2gtk-4.1-dev libxkbcommon-x11-dev on Debian and Ubuntu.
set -euo pipefail
prefix=$(realpath -m "${1:-$HOME/.local}")
cd "$(dirname "$0")/.."

id=com.rokartur.BetterLetter
root=${DESTDIR:-}$prefix
# A panic names its source file, and the folders of whoever built the app would go along.
# Encoded, for RUSTFLAGS falls apart at a space in either of them.
read -ra flags <<< "${RUSTFLAGS:-}"
flags+=("--remap-path-prefix=$HOME=~" "--remap-path-prefix=$(pwd -P)=betterletter")
CARGO_ENCODED_RUSTFLAGS=$(IFS=$'\x1f'; printf %s "${flags[*]}")
export CARGO_ENCODED_RUSTFLAGS

target=${CARGO_TARGET_DIR:-target}
# Named outright, for the user's own cargo configuration may have another place.
cargo build --release --locked --target-dir "$target"
install -Dm755 "$target/release/betterletter" "$root/bin/betterletter"
install -Dm644 "linux/$id.desktop" "$root/share/applications/$id.desktop"
install -Dm644 "linux/$id.svg" "$root/share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 LICENSE "$root/share/licenses/betterletter/LICENSE"
scripts/licenses.py > "$root/share/licenses/betterletter/Licenses.txt"

if [ -z "${DESTDIR:-}" ]; then
    # Not every desktop starts programs with ~/.local/bin in its path.
    sed -i "s|^Exec=betterletter|Exec=\"$prefix/bin/betterletter\"|" "$root/share/applications/$id.desktop"
    # Without it no program finds out that mail links can go here.
    update-desktop-database -q "$root/share/applications" || echo "mail links will not open here: install desktop-file-utils and run this again" >&2
    touch "$root/share/icons/hicolor"
fi
echo "installed $root/bin/betterletter"
