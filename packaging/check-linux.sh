#!/usr/bin/env bash
# Verify the two locally built packages without installing either one.
set -euo pipefail
export LC_ALL=C
cd "$1"
arch=$2
case "$arch" in
    x86_64) deb_arch=amd64; machine='Advanced Micro Devices X86-64' ;;
    aarch64) deb_arch=arm64; machine='AArch64' ;;
    *) echo "Unsupported architecture" >&2; exit 1 ;;
esac

manifest="SHA256SUMS-$arch"
sha256sum -c "$manifest"
mapfile -t packages < <(awk '{print $2}' "$manifest")
[[ ${#packages[@]} == 2 ]]
deb=${packages[0]}
pkg=${packages[1]}
[[ $deb == misty-bridge_*_"$deb_arch".deb && $pkg == misty-bridge-*-"$arch".pkg.tar.zst ]]
[[ $(dpkg-deb -f "$deb" Package) == misty-bridge ]]
[[ $(dpkg-deb -f "$deb" Architecture) == "$deb_arch" ]]

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
dpkg-deb -R "$deb" "$work/deb"
(cd "$work/deb" && md5sum --quiet -c DEBIAN/md5sums)
mkdir "$work/arch"
bsdtar -xf "$pkg" -C "$work/arch"
grep -Fxq 'pkgname = misty-bridge' "$work/arch/.PKGINFO"
grep -Fxq "arch = $arch" "$work/arch/.PKGINFO"
gzip -t "$work/arch/.MTREE"
diff -qr "$work/deb/usr" "$work/arch/usr"
for tree in deb arch; do
    root="$work/$tree/usr"
    test -x "$root/bin/misty-bridge"
    test -x "$root/bin/misty-bridge-update"
    test -s "$root/lib/udev/rules.d/70-misty-bridge.rules"
    test -s "$root/share/applications/net.mistyhome.Bridge.desktop"
    actual=$(readelf -h "$root/bin/misty-bridge" | awk -F': *' '/Machine:/ {print $2}')
    [[ $actual == "$machine" ]]
done
echo "Matching DEB and Arch payloads for $arch"
