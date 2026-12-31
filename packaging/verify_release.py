"""Verify exactly the seven files for one tag before creating SHA256SUMS."""
import argparse
import hashlib
from pathlib import Path
import re


def expected_files(tag):
    match = re.fullmatch(r"v([0-9]+[.][0-9]+[.][0-9]+)(?:-([A-Za-z0-9.]+(?:-[A-Za-z0-9.]+)*))?", tag)
    if not match:
        raise ValueError("Invalid release tag")
    base, suffix = match.groups()
    deb = base + ("." + suffix.replace("-", ".") if suffix else "")
    arch = base + (suffix.replace("-", "") if suffix else "")
    expected = {
        "SHA256SUMS-firmware": {
            "misty-bridge-bootloader-128.bin",
            "misty-bridge-stm32f103.elf",
            "misty-bridge-factory-128.hex",
        }
    }
    for machine, deb_machine in (("x86_64", "amd64"), ("aarch64", "arm64")):
        expected[f"SHA256SUMS-{machine}"] = {
            f"misty-bridge_{deb}-2_{deb_machine}.deb",
            f"misty-bridge-{arch}-2-{machine}.pkg.tar.zst",
        }
    return expected


def verify(directory, tag):
    expected = expected_files(tag)
    names = set(expected).union(*expected.values())
    files = list(directory.iterdir())
    if {p.name for p in files} != names or any(
        p.is_symlink() or not p.is_file() or not p.stat().st_size for p in files
    ):
        raise ValueError("Incomplete or unexpected release files. Use a clean staging directory")
    combined = []
    for manifest, group in expected.items():
        lines = []
        for name in sorted(group):
            with (directory / name).open("rb") as f:
                digest = hashlib.file_digest(f, "sha256").hexdigest()
            lines.append(f"{digest}  {name}")
        if sorted((directory / manifest).read_text(encoding="ascii").splitlines()) != sorted(lines):
            raise ValueError(f"Manifest mismatch in {manifest}")
        combined.extend(lines)
    with (directory / "SHA256SUMS").open("x", encoding="ascii") as f:
        f.writelines(line + "\n" for line in combined)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("tag")
    args = parser.parse_args()
    try:
        verify(args.directory, args.tag)
    except (ValueError, OSError) as error:
        parser.error(str(error))
