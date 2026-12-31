#!/usr/bin/env bash
set -euo pipefail

repo=anothermist/Misty_Bridge
case "$(uname -m)" in
    x86_64) arch=x86_64; deb_arch=amd64 ;;
    aarch64) arch=aarch64; deb_arch=arm64 ;;
    *) echo "Unsupported architecture" >&2; exit 1 ;;
esac

if [[ -f /etc/arch-release ]] && command -v pacman >/dev/null; then
    suffix="-${arch}.pkg.tar.zst"
    family=arch
elif command -v dpkg >/dev/null && command -v apt >/dev/null; then
    suffix="_${deb_arch}.deb"
    family=deb
else
    echo "Unsupported distribution" >&2; exit 1
fi

for cmd in curl python3 sha256sum sudo; do
    command -v "$cmd" >/dev/null || { echo "Missing command: $cmd" >&2; exit 1; }
done

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
curl --proto '=https' --proto-redir '=https' --connect-timeout 15 --max-time 300 -fsSL --retry 3 "https://api.github.com/repos/$repo/releases?per_page=100" -o "$tmp/releases.json"

python3 - "$tmp/releases.json" "$suffix" > "$tmp/assets" <<'PYMETA'
import json, re, sys
releases = json.load(open(sys.argv[1]))
if not isinstance(releases, list):
    sys.exit('Invalid GitHub API response')
for release in sorted(releases, key=lambda r: r.get('published_at') or '', reverse=True):
    if release.get('draft'):
        continue
    entries = release.get('assets', [])
    assets = {a['name']: a['browser_download_url'] for a in entries}
    if len(assets) != len(entries):
        sys.exit('Duplicate asset name')
    matches = [n for n in assets if n.startswith('misty-bridge') and n.endswith(sys.argv[2]) and re.fullmatch(r'[A-Za-z0-9._~+\-]+', n)]
    if len(matches) == 1 and 'SHA256SUMS' in assets:
        name = matches[0]
        urls = [assets[name], assets['SHA256SUMS']]
        tag = release.get('tag_name', '')
        if not re.fullmatch(r'v[0-9]+[.][0-9]+[.][0-9]+(?:-[A-Za-z0-9.-]+)?', tag):
            sys.exit('Unexpected release tag')
        prefix = f'https://github.com/anothermist/Misty_Bridge/releases/download/{tag}/'
        if urls != [prefix + name, prefix + 'SHA256SUMS']:
            sys.exit('Unexpected asset URL')
        base, _, pre = tag[1:].partition('-')
        suffix = sys.argv[2]
        if suffix.endswith('.deb'):
            package = 'misty-bridge_'
            version = base + ('~' + pre.replace('-', '.') if pre else '')
        else:
            package = 'misty-bridge-'
            version = base + pre.replace('-', '')
        stem = package + version.replace('~', '.')
        revision = re.fullmatch(re.escape(stem) + r'-([0-9]+)' + re.escape(suffix), name)
        if not revision:
            sys.exit('Package filename does not match the release tag')
        print(name, *urls, version + '-' + revision[1], sep='\n')
        break
else:
    sys.exit('No compatible published release found')
PYMETA
mapfile -t assets < "$tmp/assets"
name=${assets[0]}
curl --proto '=https' --proto-redir '=https' --connect-timeout 15 --max-time 300 -fsSL --retry 3 "${assets[1]}" -o "$tmp/$name"
curl --proto '=https' --proto-redir '=https' --connect-timeout 15 --max-time 300 -fsSL --retry 3 "${assets[2]}" -o "$tmp/SHA256SUMS"
python3 - "$tmp" "$name" <<'PYCHECK'
from pathlib import Path
import hashlib, sys
root, name = Path(sys.argv[1]), sys.argv[2]
checks = [line.split()[0] for line in (root/'SHA256SUMS').read_text().splitlines() if len(line.split()) == 2 and line.split()[1].lstrip('*') == name]
with (root/name).open('rb') as f:
    actual = hashlib.file_digest(f, 'sha256').hexdigest()
if checks != [actual]:
    sys.exit('SHA256 verification failed')
print('SHA256 verified:', name)
PYCHECK

check_version() {
    if [[ $1 != "${assets[3]}" ]]; then
        echo "Package version does not match the release asset" >&2
        exit 1
    fi
}

if [[ "$family" == arch ]]; then
    metadata=$(LC_ALL=C pacman -Qip "$tmp/$name")
    package_field() {
        awk -v key="$1" '$1 == key && $2 == ":" {print $3}' <<< "$metadata"
    }
    if [[ $(package_field Name) != misty-bridge || $(package_field Architecture) != "$arch" ]]; then
        echo "Unexpected Arch package name or architecture" >&2
        exit 1
    fi
    candidate=$(package_field Version)
    check_version "$candidate"
    current=$(pacman -Q misty-bridge 2>/dev/null | awk '{print $2}' || true)
    if [[ -n "$current" ]] && [[ $(vercmp "$candidate" "$current") -le 0 ]]; then
        echo "Already installed: $current (release: $candidate)"; exit 0
    fi
    sudo pacman -U "$tmp/$name"
else
    if [[ $(dpkg-deb -f "$tmp/$name" Package) != misty-bridge || $(dpkg-deb -f "$tmp/$name" Architecture) != "$deb_arch" ]]; then
        echo "Unexpected DEB package name or architecture" >&2
        exit 1
    fi
    candidate=$(dpkg-deb -f "$tmp/$name" Version)
    check_version "$candidate"
    current=$(dpkg-query -W -f='${Version}' misty-bridge 2>/dev/null || true)
    state=$(dpkg-query -W -f='${db:Status-Status}' misty-bridge 2>/dev/null || true)
    if [[ "$state" == installed ]] && dpkg --compare-versions "$current" ge "$candidate"; then
        echo "Already installed: $current (release: $candidate)"; exit 0
    fi
    # APT may sandbox downloads as _apt; the package and parent must be readable.
    chmod 755 "$tmp"
    chmod 644 "$tmp/$name"
    if command -v nala >/dev/null; then
        sudo nala install "$tmp/$name"
    else
        sudo apt install "$tmp/$name"
    fi
fi
sudo udevadm control --reload-rules
printf '\nMisty Bridge installed. Reconnect USB controllers if needed.\nRestart Misty Bridge from the application menu.\n'
