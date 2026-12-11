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
curl -fsSL --retry 3 "https://api.github.com/repos/$repo/releases?per_page=100" -o "$tmp/releases.json"

python3 - "$tmp/releases.json" "$suffix" > "$tmp/assets" <<'PYMETA'
import json, re, sys
releases = json.load(open(sys.argv[1]))
if not isinstance(releases, list):
    sys.exit('Invalid GitHub API response')
for release in sorted(releases, key=lambda r: r.get('published_at') or '', reverse=True):
    if release.get('draft'):
        continue
    assets = {a['name']: a['browser_download_url'] for a in release.get('assets', [])}
    matches = [n for n in assets if n.startswith('misty-bridge') and n.endswith(sys.argv[2]) and re.fullmatch(r'[A-Za-z0-9._~+\-]+', n)]
    if len(matches) == 1 and 'SHA256SUMS' in assets:
        name = matches[0]
        urls = [assets[name], assets['SHA256SUMS']]
        if not all(u.startswith('https://github.com/anothermist/Misty_Bridge/releases/download/') for u in urls):
            sys.exit('Unexpected asset URL')
        print(name, *urls, sep='\n')
        break
else:
    sys.exit('No compatible published release found')
PYMETA
mapfile -t assets < "$tmp/assets"
name=${assets[0]}
curl -fsSL --retry 3 "${assets[1]}" -o "$tmp/$name"
curl -fsSL --retry 3 "${assets[2]}" -o "$tmp/SHA256SUMS"
python3 - "$tmp" "$name" <<'PYCHECK'
from pathlib import Path
import hashlib, sys
root, name = Path(sys.argv[1]), sys.argv[2]
checks = [line.split()[0] for line in (root/'SHA256SUMS').read_text().splitlines() if len(line.split()) == 2 and line.split()[1].lstrip('*') == name]
legacy_names = {
    "misty-bridge_0.0.1.alpha-1_amd64.deb":
        "misty-bridge_0.0.1~alpha-1_amd64.deb",
    "misty-bridge_0.0.1.alpha-1_arm64.deb":
        "misty-bridge_0.0.1~alpha-1_arm64.deb",
}
if not checks and name in legacy_names:
    checks = [
        line.split()[0]
        for line in (root/'SHA256SUMS').read_text().splitlines()
        if len(line.split()) == 2
        and line.split()[1].lstrip('*') == legacy_names[name]
    ]
with (root/name).open('rb') as f:
    actual = hashlib.file_digest(f, 'sha256').hexdigest()
if checks != [actual]:
    sys.exit('SHA256 verification failed')
print('SHA256 verified:', name)
PYCHECK

if [[ "$family" == arch ]]; then
    candidate=$(pacman -Qp "$tmp/$name" | awk '{print $2}')
    current=$(pacman -Q misty-bridge 2>/dev/null | awk '{print $2}' || true)
    if [[ -n "$current" ]] && [[ $(vercmp "$candidate" "$current") -le 0 ]]; then
        echo "Already installed: $current (release: $candidate)"; exit 0
    fi
    sudo pacman -U "$tmp/$name"
else
    candidate=$(dpkg-deb -f "$tmp/$name" Version)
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
