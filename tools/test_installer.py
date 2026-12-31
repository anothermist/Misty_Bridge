"""Offline installer checks. No package manager, network or elevated privileges."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / 'packaging/install.sh'


class Installer(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.marker = self.root / 'sudo.log'
        self.source = self.root / 'install.sh'
        # Exercise both distribution branches on one host.
        self.source.write_text(SCRIPT.read_text().replace(
            '[[ -f /etc/arch-release ]]', '[[ "$FAMILY" == arch ]]'))
        self.stub('uname', 'echo "$MACHINE"')
        self.stub('curl', """
while [[ $1 == -* ]]; do
    case "$1" in
        --proto|--proto-redir|--retry|--connect-timeout|--max-time) shift 2 ;;
        *) shift ;;
    esac
done
[[ $2 == -o ]]
case "$1" in
    https://api.github.com/*) cp "$MOCK/releases" "$3" ;;
    */SHA256SUMS) cp "$MOCK/sums" "$3" ;;
    *) printf package > "$3" ;;
esac""")
        self.stub('sudo', 'echo "$*" >> "$MOCK/sudo.log"')
        self.stub('pacman', """
if [[ $1 == -Q ]]; then
    [[ -n $CURRENT ]] || exit 1
    echo "misty-bridge $CURRENT"
    exit
fi
[[ $1 == -Qip ]] || exit 1
printf 'Name     : %s\\nArchitecture : %s\\nVersion   : %s\\n' "$PKG" "$ARCH" "$VERSION" """.rstrip())
        self.stub('dpkg-deb', """
case "$3" in
    Version) echo "$VERSION" ;;
    Architecture) echo "$ARCH" ;;
    Package) echo "$PKG" ;;
    *) exit 1 ;;
esac""")
        self.stub('dpkg-query', """
[[ -n $CURRENT ]] || exit 1
if [[ $2 == *Version* ]]; then echo "$CURRENT"; else echo installed; fi""")
        self.stub('vercmp', '[[ $1 == 0.0.5-2 && $2 == 0.0.6-2 ]] && echo -1')
        self.stub('dpkg', '[[ $* == "--compare-versions 0.0.6-2 ge 0.0.5-2" ]]')
        for name in ['apt', 'nala', 'udevadm']:
            self.stub(name, 'exit 1')

    def stub(self, name, body):
        path = self.root / name
        path.write_text('#!/bin/bash\nset -eu\n' + body + '\n')
        path.chmod(0o700)

    def check_install(self, family, machine, fault=None):
        arch = machine if family == 'arch' else {'x86_64': 'amd64', 'aarch64': 'arm64'}[machine]
        tag = 'v0.0.5-alpha-1' if fault == 'prerelease' else 'v0.0.5'
        release = '0.0.4' if fault == 'filename' else '0.0.5'
        if fault == 'prerelease':
            release += 'alpha1' if family == 'arch' else '~alpha.1'
        version = release + ('-1' if fault == 'revision' else '-2')
        name = (f'misty-bridge-{version}-{arch}.pkg.tar.zst' if family == 'arch'
                else f'misty-bridge_{version.replace("~", ".")}_{arch}.deb')
        prefix = f'https://github.com/anothermist/Misty_Bridge/releases/download/{tag}/'
        assets = [{'name': n, 'browser_download_url': prefix + n} for n in (name, 'SHA256SUMS')]
        if fault == 'tag':
            assets[1]['browser_download_url'] = prefix.replace('v0.0.5', 'v0.0.4') + 'SHA256SUMS'
        if fault == 'duplicate':
            assets.append(assets[0])
        (self.root / 'releases').write_text(json.dumps([{'tag_name': tag, 'assets': assets}]))
        digest = hashlib.sha256(b'package').hexdigest() if fault != 'digest' else '0' * 64
        (self.root / 'sums').write_text(f'{digest}  {name}\n' * (2 if fault == 'duplicate-digest' else 1))
        self.marker.unlink(missing_ok=True)
        env = dict(PATH=f'{self.root}:/usr/bin:/bin', MOCK=str(self.root), FAMILY=family,
                   MACHINE=machine, ARCH='wrong' if fault == 'arch' else arch,
                   VERSION='0.0.6-2' if fault == 'version' else version,
                   CURRENT='0.0.6-2' if fault == 'newer' else '',
                   PKG='other' if fault == 'name' else 'misty-bridge')
        result = subprocess.run(['/bin/bash', self.source], env=env, capture_output=True, text=True)
        install = fault in (None, 'prerelease', 'revision')
        self.assertEqual(result.returncode == 0, install or fault == 'newer', result.stderr)
        self.assertEqual(self.marker.exists(), install)
        if install:
            self.assertIn(name, self.marker.read_text())

    def test_packages_and_rejections(self):
        for family in ['arch', 'deb']:
            for machine in ['x86_64', 'aarch64']:
                for fault in [None, 'tag', 'duplicate', 'digest', 'duplicate-digest', 'arch', 'name',
                              'filename', 'version', 'prerelease', 'revision', 'newer']:
                    with self.subTest(family=family, machine=machine, fault=fault):
                        self.check_install(family, machine, fault)


if __name__ == '__main__':
    unittest.main()
