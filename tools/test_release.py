"""Exercise the publish gate without a GitHub token, a network or a release."""
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "packaging"))
from verify_release import verify


class ReleaseTests(unittest.TestCase):
    def stage(self, suffix=""):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        for manifest, names in {
            "x86_64": [f"misty-bridge_0.0.5{'.alpha.1' if suffix else ''}-2_amd64.deb",
                       f"misty-bridge-0.0.5{suffix}-2-x86_64.pkg.tar.zst"],
            "aarch64": [f"misty-bridge_0.0.5{'.alpha.1' if suffix else ''}-2_arm64.deb",
                        f"misty-bridge-0.0.5{suffix}-2-aarch64.pkg.tar.zst"],
            "firmware": ["misty-bridge-bootloader-128.bin", "misty-bridge-stm32f103.elf",
                         "misty-bridge-factory-128.hex"],
        }.items():
            lines = []
            for name in names:
                data = name.encode()
                (root / name).write_bytes(data)
                lines.append(f"{hashlib.sha256(data).hexdigest()}  {name}\n")
            (root / f"SHA256SUMS-{manifest}").write_text("".join(lines))
        return root

    def test_stable_and_prerelease(self):
        for suffix, tag in [("", "v0.0.5"), ("alpha1", "v0.0.5-alpha-1")]:
            root = self.stage(suffix)
            verify(root, tag)
            self.assertEqual(len((root / "SHA256SUMS").read_text().splitlines()), 7)
            subprocess.run(["sha256sum", "--quiet", "--strict", "-c", "SHA256SUMS"],
                           cwd=root, check=True)

    def test_rejected_before_writing(self):
        for case in ("extra", "missing", "modified", "duplicate", "swapped", "symlink", "tag"):
            with self.subTest(case=case):
                root = self.stage()
                binary = next(root.glob("*.bin"))
                manifest = root / "SHA256SUMS-firmware"
                if case == "extra":
                    (root / "stale.bin").write_bytes(b"x")
                elif case == "missing":
                    binary.unlink()
                elif case == "modified":
                    binary.write_bytes(b"modified")
                elif case == "duplicate":
                    manifest.write_text(manifest.read_text() * 2)
                elif case == "swapped":
                    x, y = root / "SHA256SUMS-aarch64", root / "SHA256SUMS-x86_64"
                    a, b = x.read_bytes(), y.read_bytes()
                    x.write_bytes(b)
                    y.write_bytes(a)
                elif case == "symlink":
                    binary.unlink()
                    binary.symlink_to(manifest)
                with self.assertRaises(ValueError):
                    verify(root, "v0.0.6" if case == "tag" else "v0.0.5")
                self.assertFalse((root / "SHA256SUMS").exists())


if __name__ == "__main__":
    unittest.main()
