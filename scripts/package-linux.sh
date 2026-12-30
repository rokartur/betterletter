#!/usr/bin/env bash
# Packs BetterLetter for Debian and Fedora: dist/betterletter-<version>-<arch>.deb and .rpm, for the architecture it runs
# on. The release takes both x86_64 and aarch64 (--platform linux/amd64 and linux/arm64):
#
#   docker build --platform linux/amd64 -t betterletter-linux linux
#   docker run --rm --platform linux/amd64 -v "$PWD:/src" -w /src betterletter-linux scripts/package-linux.sh
#
# Read by the build itself: the same as in bundle.sh.
set -euo pipefail
cd "$(dirname "$0")/.."

arch=$(uname -m)
debian=$(dpkg --print-architecture)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# To both kinds of package 0.2.0~beta.1 is older than 0.2.0, and 0.2.0-beta.1 is newer.
sortable=${version/-/\~}
about="A mail client for any address: iCloud, Outlook, Google or a custom domain"
maintainer="Artur Rok <rokartur@users.noreply.github.com>"
page=https://github.com/rokartur/betterletter
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root
DESTDIR=$root scripts/install-linux.sh /usr
strip "$root/usr/bin/betterletter"
mkdir -p dist

# dpkg-shlibdeps wants a source package around it.
mkdir "$work/debian" "$root/DEBIAN"
printf 'Source: betterletter\n\nPackage: betterletter\nArchitecture: %s\n' "$debian" > "$work/debian/control"
depends=$(cd "$work" && dpkg-shlibdeps -O "$root/usr/bin/betterletter" | sed -n 's/^shlibs:Depends=//p')
[ -n "$depends" ] || { echo "dpkg-shlibdeps found no libraries" >&2; exit 1; }
cat > "$root/DEBIAN/control" <<END
Package: betterletter
Version: $sortable
Architecture: $debian
Maintainer: $maintainer
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $depends, libvulkan1
Recommends: mesa-vulkan-drivers
Section: mail
Priority: optional
Homepage: $page
Description: $about
END
dpkg-deb --root-owner-group --build "$root" "dist/betterletter-$version-$arch.deb"
rm -r "$root/DEBIAN"

# rpmbuild finds the libraries by itself. The files are stripped already.
cat > "$work/betterletter.spec" <<END
%global debug_package %{nil}
%global __os_install_post %{nil}
Name: betterletter
Version: $sortable
Release: 1
Summary: $about
License: GPL-3.0-or-later
URL: $page
Requires: libvulkan.so.1()(64bit)
Recommends: mesa-vulkan-drivers
%description
$about.
%install
cp -a $root/usr %{buildroot}/usr
%files
%license /usr/share/licenses/betterletter
/usr/bin/betterletter
/usr/share/applications/com.rokartur.BetterLetter.desktop
/usr/share/icons/hicolor/scalable/apps/com.rokartur.BetterLetter.svg
END
rpmbuild -bb --quiet --define "_topdir $work/rpm" "$work/betterletter.spec"
cp "$work"/rpm/RPMS/"$arch"/*.rpm "dist/betterletter-$version-$arch.rpm"
echo "wrote dist/betterletter-$version-$arch.deb and .rpm"
