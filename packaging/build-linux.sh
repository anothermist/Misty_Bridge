#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -nE 's/^version = "([^\"]+)"$/\1/p' desktop/Cargo.toml | head -n1)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9.]+(-[A-Za-z0-9.]+)*)?$ ]]
if [[ ${GITHUB_REF_TYPE:-} == tag && ${GITHUB_REF_NAME:-} != "v$version" ]]; then
    echo "Release tag must be v$version" >&2; exit 1
fi
if (( $# == 0 )); then
    # Native release builds always compile the locked sources and bundle assets.
    case "$(uname -m)" in x86_64|aarch64) ;; *) exit 1 ;; esac
    export SLINT_EMBED_RESOURCES=true
    target_dir=${CARGO_TARGET_DIR:-desktop/target}
    cargo build --manifest-path desktop/Cargo.toml --release --locked --target-dir "$target_dir" -j 2
    binary="$target_dir/release/desktop"
    libraries=$(LC_ALL=C ldd "$binary")
    printf '%s\n' "$libraries"
    if [[ $libraries == *"not found"* ]]; then
        echo "Missing runtime libraries" >&2
        exit 1
    fi
    out="$PWD/dist"
elif (( $# == 3 )) && [[ "$1" == --stage-binary && -z ${GITHUB_ACTIONS:-} ]]; then
    # Local cross-build verification. Keep test packages out of release artifacts.
    binary=$(realpath -e "$2")
    out=$(realpath -m "$3")
    [[ "$out" != "$PWD/dist" && "$out" != "$PWD/dist/"* ]]
else
    echo "Usage: bash packaging/build-linux.sh [--stage-binary ELF OUTPUT_DIR]" >&2
    exit 1
fi
machine=$(LC_ALL=C readelf -h "$binary" | awk -F': *' '/Machine:/ {print $2}')
case "$machine" in
    'Advanced Micro Devices X86-64') arch=x86_64; deb_arch=amd64 ;;
    AArch64) arch=aarch64; deb_arch=arm64 ;;
    *) echo "Unsupported executable architecture" >&2; exit 1 ;;
esac
strip_tool=strip
if [[ "$arch" != "$(uname -m)" ]]; then
    [[ $# == 3 ]] || { echo "Unexpected native architecture" >&2; exit 1; }
    strip_tool="$arch-linux-gnu-strip"
fi
mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
stage="$tmp/stage"
install -Dm755 "$binary" "$stage/usr/bin/misty-bridge"
"$strip_tool" "$stage/usr/bin/misty-bridge"
if (( $# == 0 )); then
    # Only run the native executable built from this checkout.
    python3 -B tools/test_launch.py "$stage/usr/bin/misty-bridge"
fi
install -Dm755 packaging/install.sh "$stage/usr/bin/misty-bridge-update"
install -Dm644 packaging/misty-bridge.desktop "$stage/usr/share/applications/net.mistyhome.Bridge.desktop"
install -Dm644 desktop/ui/assets/icons/purple.svg "$stage/usr/share/icons/hicolor/scalable/apps/net.mistyhome.Bridge.svg"
install -Dm644 packaging/70-misty-bridge.rules "$stage/usr/lib/udev/rules.d/70-misty-bridge.rules"
install -Dm644 LICENSE "$stage/usr/share/licenses/misty-bridge/LICENSE"
install -Dm644 packaging/licenses/desktop.txt "$stage/usr/share/doc/misty-bridge/licenses-desktop.txt"
install -Dm644 packaging/licenses/stm32f103.txt "$stage/usr/share/doc/misty-bridge/licenses-firmware.txt"
install -Dm644 desktop/ui/assets/icons/LICENSE-Lucide.txt "$stage/usr/share/licenses/misty-bridge/Lucide.txt"
install -Dm644 desktop/vendor/sctk-adwaita/LICENSE "$stage/usr/share/licenses/misty-bridge/sctk-adwaita.txt"
install -Dm644 firmware/stm32f103/fonts/OFL.txt "$stage/usr/share/licenses/misty-bridge/RobotoMono.txt"

install -Dm644 packaging/licenses/Cantarell.txt "$stage/usr/share/licenses/misty-bridge/Cantarell.txt"
install -Dm644 packaging/licenses/NotoColorEmoji.txt "$stage/usr/share/licenses/misty-bridge/NotoColorEmoji.txt"

{
    printf 'Misty Bridge\nSource: https://github.com/anothermist/Misty_Bridge\n\n'
    for license in "$stage/usr/share/licenses/misty-bridge/"* "$stage/usr/share/doc/misty-bridge/"*.txt; do
        printf '\n===== %s =====\n\n' "$(basename "$license")"
        cat "$license"
    done
} > "$stage/usr/share/doc/misty-bridge/copyright"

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
Depends: libc6 (>= 2.41), libgcc-s1, libudev1, libfontconfig1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libx11-6, libxcb1, libegl1, libgl1, libglib2.0-bin, curl, python3, dfu-util, ca-certificates, sudo, udev
Recommends: pipewire-bin | pulseaudio-utils | alsa-utils, libgl1-mesa-dri
Description: Misty Bridge hardware and home automation bridge
 Rust desktop application for STM32 USB controllers and Home Assistant.
EOF
(
    cd "$tmp/deb"
    find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums
)
dpkg-deb --root-owner-group --build "$tmp/deb" "$out/misty-bridge_${debver//~/.}_${deb_arch}.deb"
dpkg-deb --info "$out/misty-bridge_${debver//~/.}_${deb_arch}.deb"

# Arch / Arch Linux ARM package metadata and filesystem manifest.
size=$(du -sb "$stage/usr" | cut -f1)
cat > "$stage/.PKGINFO" <<EOF
pkgname = misty-bridge
pkgbase = misty-bridge
license = GPL-3.0-only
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
depend = systemd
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
depend = ca-certificates
depend = sudo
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
        zstd -f -T2 -12 -o "$out/misty-bridge-${archver}-${arch}.pkg.tar.zst"
)
bsdtar -tf "$out/misty-bridge-${archver}-${arch}.pkg.tar.zst"
(cd "$out"; sha256sum -- "misty-bridge_${debver//~/.}_${deb_arch}.deb" "misty-bridge-${archver}-${arch}.pkg.tar.zst" > "SHA256SUMS-$arch")

bash packaging/check-linux.sh "$out" "$arch"
