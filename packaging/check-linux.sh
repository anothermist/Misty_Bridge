#!/usr/bin/env bash
# Verify the two locally built packages without installing either one.
set -euo pipefail
export LC_ALL=C
repo=$(cd "$(dirname -- "$0")/.." && pwd)
app=""
if [[ -n ${3:-} ]]; then app=$(realpath -e -- "$3"); fi
cd "$1"
arch=$2
case "$arch" in
    x86_64) deb_arch=amd64; machine='Advanced Micro Devices X86-64' ;;
    aarch64) deb_arch=arm64; machine='AArch64' ;;
    *) echo "Unsupported architecture" >&2; exit 1 ;;
esac

manifest="SHA256SUMS-$arch"
sha256sum --strict -c "$manifest"
mapfile -t packages < <(awk '{print $2}' "$manifest")
[[ ${#packages[@]} == 2 ]]
deb=${packages[0]}
pkg=${packages[1]}
[[ $deb == misty-bridge_*_"$deb_arch".deb && $pkg == misty-bridge-*-"$arch".pkg.tar.zst ]]
[[ $(dpkg-deb -f "$deb" Package) == misty-bridge ]]
[[ $(dpkg-deb -f "$deb" Architecture) == "$deb_arch" ]]
deb_version=$(dpkg-deb -f "$deb" Version)
[[ "$deb" == "misty-bridge_${deb_version//~/.}_${deb_arch}.deb" ]]

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
dpkg-deb -R "$deb" "$work/deb"
(cd "$work/deb" && md5sum --quiet -c DEBIAN/md5sums)
mkdir "$work/arch"
bsdtar -xf "$pkg" -C "$work/arch"
grep -Fxq 'pkgname = misty-bridge' "$work/arch/.PKGINFO"
grep -Fxq "arch = $arch" "$work/arch/.PKGINFO"
(
    cd "$work/arch"
    version=$(sed -n 's/^pkgver = //p' .PKGINFO)
    [[ "$pkg" == "misty-bridge-$version-$arch.pkg.tar.zst" ]]
    # All staged filenames are plain ASCII without spaces. Compare the complete
    # set instead of using archive-provided paths as arguments to sha256sum.
    gzip -dc .MTREE | awk '{
        for (i=2; i<=NF; ++i) if ($i ~ /^sha256(digest)?=/) {
            sub(/^[^=]+=/, "", $i)
            print $i "  " $1
        }
    }' | sort > "$work/listed"
    find ./.PKGINFO ./usr -type f -print0 | xargs -0 sha256sum | sort > "$work/actual"
    diff -u "$work/listed" "$work/actual"
)
diff -qr "$work/deb/usr" "$work/arch/usr"
for tree in deb arch; do
    root="$work/$tree/usr"
    test -x "$root/bin/misty-bridge"
    test -x "$root/bin/misty-bridge-update"
    test -s "$root/lib/udev/rules.d/70-misty-bridge.rules"
    grep -Fxq 'Exec=/usr/bin/misty-bridge --show' "$root/share/applications/net.mistyhome.Bridge.desktop"
    actual=$(readelf -h "$root/bin/misty-bridge" | awk -F': *' '/Machine:/ {print $2}')
    [[ $actual == "$machine" ]]
done
if [[ -n "$app" ]]; then
    root="$work/deb/usr"
    cmp "$repo/packaging/70-misty-bridge.rules" "$root/lib/udev/rules.d/70-misty-bridge.rules"
    cmp "$repo/packaging/install.sh" "$root/bin/misty-bridge-update"
    cmp "$repo/packaging/misty-bridge.desktop" "$root/share/applications/net.mistyhome.Bridge.desktop"
    python3 - "$root/bin/misty-bridge" "$app" <<'PYIMAGE'
import mmap
from pathlib import Path
import sys

binary, app = map(Path, sys.argv[1:])
with binary.open('rb') as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
    image = app.read_bytes()
    if not image or data.find(image) == -1:
        sys.exit('Desktop package does not contain the standalone firmware')
PYIMAGE
fi
echo "Matching DEB and Arch payloads for $arch"
