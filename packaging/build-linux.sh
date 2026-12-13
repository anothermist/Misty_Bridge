#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -nE 's/^version = "([^\"]+)"$/\1/p' desktop/Cargo.toml | head -n1)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9.]+(-[A-Za-z0-9.]+)*)?$ ]]
if [[ ${GITHUB_REF_TYPE:-} == tag && ${GITHUB_REF_NAME:-} != "v$version" ]]; then
    echo "Release tag must be v$version" >&2; exit 1
fi
case "$(uname -m)" in
    x86_64) arch=x86_64; deb_arch=amd64 ;;
    aarch64) arch=aarch64; deb_arch=arm64 ;;
    *) exit 1 ;;
esac

# Build natively against Debian 13's glibc. Bundle UI assets in the binary.
export SLINT_EMBED_RESOURCES=true
cargo build --manifest-path desktop/Cargo.toml --release --locked -j 2
binary=desktop/target/release/desktop
ldd "$binary"
strip "$binary"

out="$PWD/dist"
mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
stage="$tmp/stage"
install -Dm755 "$binary" "$stage/usr/bin/misty-bridge"
install -Dm755 packaging/install.sh "$stage/usr/bin/misty-bridge-update"
install -Dm644 packaging/misty-bridge.desktop "$stage/usr/share/applications/net.mistyhome.Bridge.desktop"
install -Dm644 desktop/ui/assets/icons/purple.svg "$stage/usr/share/icons/hicolor/scalable/apps/net.mistyhome.Bridge.svg"
install -Dm644 packaging/70-misty-bridge.rules "$stage/usr/lib/udev/rules.d/70-misty-bridge.rules"
if [[ -f LICENSE ]]; then
    install -Dm644 LICENSE "$stage/usr/share/licenses/misty-bridge/LICENSE"
fi

# Debian / Armbian
base=${version%%-*}
if [[ "$version" == *-* ]]; then
    suffix=${version#*-}
    debver="$base~${suffix//-/.}-2"
    archver="$base${suffix//-/}-2"
else
    debver="$base-2"
    archver="$base-2"
fi
cp -a "$stage" "$tmp/deb"
mkdir -p "$tmp/deb/DEBIAN"
cat > "$tmp/deb/DEBIAN/control" <<EOF
Package: misty-bridge
Version: $debver
Architecture: $deb_arch
Maintainer: Misty
Homepage: https://github.com/anothermist/Misty_Bridge
Section: utils
Priority: optional
Depends: libc6 (>= 2.41), libgcc-s1, libudev1, libfontconfig1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libx11-6, libxcb1, libegl1, libgl1, libglib2.0-bin, curl, python3, dfu-util
Recommends: pipewire-bin | pulseaudio-utils | alsa-utils, libgl1-mesa-dri
Description: Misty Bridge hardware and home automation bridge
 Rust desktop application for STM32 USB controllers and Home Assistant.
EOF
dpkg-deb --root-owner-group --build "$tmp/deb" "$out/misty-bridge_${debver//~/.}_${deb_arch}.deb"
dpkg-deb --info "$out/misty-bridge_${debver//~/.}_${deb_arch}.deb"

# Arch / Arch Linux ARM package metadata and filesystem manifest.
size=$(du -sb "$stage/usr" | cut -f1)
cat > "$stage/.PKGINFO" <<EOF
pkgname = misty-bridge
pkgbase = misty-bridge
xdata = pkgtype=pkg
pkgver = $archver
pkgdesc = Misty Bridge hardware and home automation bridge
url = https://github.com/anothermist/Misty_Bridge
builddate = $(date +%s)
packager = Misty
size = $size
arch = $arch
depend = glibc>=2.41
depend = gcc-libs
depend = systemd-libs
depend = fontconfig
depend = libxkbcommon
depend = libxkbcommon-x11
depend = wayland
depend = libx11
depend = libxcb
depend = libglvnd
depend = glib2
depend = curl
depend = python
depend = dfu-util
optdepend = libpulse: paplay sound playback
optdepend = pipewire: pw-play sound playback
optdepend = alsa-utils: aplay sound playback
EOF
(
    cd "$stage"
    bsdtar --uid 0 --gid 0 --uname root --gname root --format=mtree \
        --options='!all,use-set,type,uid,gid,mode,time,size,md5,sha256,link' \
        -czf .MTREE .PKGINFO usr
    bsdtar --uid 0 --gid 0 --uname root --gname root -cf - .PKGINFO .MTREE usr |
        zstd -T2 -12 -o "$out/misty-bridge-${archver}-${arch}.pkg.tar.zst"
)
bsdtar -tf "$out/misty-bridge-${archver}-${arch}.pkg.tar.zst"
(cd "$out"; sha256sum -- *.deb *.pkg.tar.zst > "SHA256SUMS-$arch")
