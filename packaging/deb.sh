#!/bin/bash
# Purpose: Build e200-sim and pack it as a deb for the Ubuntu it runs on and every later one.
# Rationale: dpkg-shlibdeps reads the needed libraries from the program, so no list can go stale.
# Constraints: Build on the oldest supported Ubuntu. The C library is compatible only upwards.
# Reference: Req: PKG-003, plans/20261231_163812_release-installers.md
# Reference: Req: PKG-008, plans/20261231_174216_release-package-names.md
#
# Usage: deb.sh OUT_DIR. It prints the path of the package.
set -euo pipefail
out=$(mkdir -p "${1:?usage: deb.sh OUT_DIR}" && cd "$1" && pwd)
cd "$(dirname "$0")/.."

id=$(packaging/build-id.sh)
version=$(cargo pkgid -p e200-cli | sed 's/.*[#@]//')
# The tilde sorts a build between releases before the release.
package_version=$version~${id##*~}
if [[ $id != *.+dirty ]] && git tag --points-at HEAD | grep -Fxq "v$version"; then
    package_version=$version
fi
SOURCE_DATE_EPOCH=$(git show -s --format=%ct HEAD)
export SOURCE_DATE_EPOCH

cargo build --release --locked -p e200-cli >&2

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
root=$tmp/root
doc=$root/usr/share/doc/e200-sim
install -Dm755 "${CARGO_TARGET_DIR:-target}/release/e200-sim" "$root/usr/bin/e200-sim"
strip "$root/usr/bin/e200-sim"
install -Dm644 LICENSE "$doc/copyright"
install -Dm644 docs/dependencies.html "$doc/dependencies.html"

mkdir "$tmp/debian"
printf 'Source: e200-sim\n\nPackage: e200-sim\nArchitecture: any\n' > "$tmp/debian/control"
depends=$(cd "$tmp" && dpkg-shlibdeps -O root/usr/bin/e200-sim | sed -n 's/^shlibs:Depends=//p')
[ -n "$depends" ] || { echo "deb: no dependencies were found" >&2; exit 1; }

mkdir "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: e200-sim
Version: $package_version
Architecture: $(dpkg --print-architecture)
Maintainer: dapperfu <dapperfu@users.noreply.github.com>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $depends
Section: devel
Priority: optional
Homepage: https://github.com/dapperfu/e200-emu-rs
Description: simulator for NXP e200 microcontrollers and their boards
 Runs the ELF file of an MPC5744P or MPC5748G on a model of the chip and its
 board, with tests in YAML, a debugger port and a control protocol.
CONTROL
find "$root" -type d -exec chmod 755 {} +

dpkg-deb --root-owner-group --build "$root" "$out/e200-emu$id.deb" >&2
echo "$out/e200-emu$id.deb"
