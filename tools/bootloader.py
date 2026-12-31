"""Offline DAPBoot validation and optional side-by-side rebuilds."""
import argparse
import hashlib
import os
import re
from pathlib import Path
import struct
import subprocess
import tarfile
import tempfile

BOOT = Path(__file__).resolve().parents[1] / "firmware/bootloader/stm32f103"
VARIANTS = {1: "", 2: "-128"}
PRODUCT = b"Misty Bridge STM32F103 Bootloader\0"


def validate(data, version):
    if not 8 <= len(data) <= 8192 or len(data) % 2:
        raise ValueError("Invalid bootloader size")
    stack, reset = struct.unpack_from("<II", data)
    if not (0x20000000 < stack <= 0x20005000 and stack % 8 == 0
            and reset & 1 and 0x08000008 <= reset < 0x08000000 + len(data)):
        raise ValueError("Invalid bootloader vectors")
    # bLength, bDescriptorType, bcdUSB, class, subclass, protocol, EP0, VID, PID.
    if not re.search(rb"\x12\x01.{6}\x09\x12\x42\xdb.{6}", data, re.DOTALL):
        raise ValueError("Missing USB device descriptor for 1209:db42")
    markers = [v for v in VARIANTS if f"Misty Bridge STM32F103 DFU v{v}\0".encode() in data]
    if PRODUCT not in data or markers != [version]:
        raise ValueError(f"Expected only the Misty Bridge DFU v{version} interface")


def checked_images():
    images = {}
    expected = (BOOT / "SHA256SUMS").read_text(encoding="ascii").splitlines()
    for version, suffix in VARIANTS.items():
        name = f"misty-bridge-bootloader{suffix}.bin"
        data = (BOOT / name).read_bytes()
        digest = hashlib.sha256(data).hexdigest()
        if expected.count(f"{digest}  {name}") != 1:
            raise ValueError(f"Missing or mismatched checksum for {name}")
        validate(data, version)
        images[version] = data
    if len(expected) != len(images):
        raise ValueError("Unexpected bootloader manifest entries")
    return images


def verify_factory_layout(path, size):
    # A binary round trip loses the absolute address. Check all HEX sections.
    info = subprocess.check_output(["arm-none-eabi-objdump", "-f", "-h", path],
                                   env=dict(os.environ, LC_ALL="C"), text=True)
    start = 0x08000000
    entry = re.search(r"^start address (0x[0-9a-fA-F]+)$", info, re.M)
    if "file format ihex" not in info or not entry or int(entry[1], 16) != start:
        raise ValueError("Invalid factory HEX entry point")
    cursor = start
    for line in info.splitlines():
        fields = line.split()
        if fields and fields[0].isdigit():
            length, vma, lma = (int(value, 16) for value in fields[2:5])
            if not length or vma != cursor or lma != cursor:
                raise ValueError("Non-contiguous or displaced factory HEX section")
            cursor += length
    if cursor != start + size or not 8192 < size <= 131072:
        raise ValueError("Invalid factory HEX extent")


def rebuild(version):
    suffix = VARIANTS[version]
    with tempfile.TemporaryDirectory() as tmp:
        with tarfile.open(BOOT / "dapboot-source.tar.gz") as archive:
            archive.extractall(tmp, filter="data")
        tree = Path(tmp) / "dapboot"
        subprocess.run(["patch", "--batch", "--fuzz=0", "-p1", "-i", BOOT / f"dapboot{suffix}.patch"],
                       cwd=tree, check=True)
        config = (tree / "src/stm32f103/bluepill/config.h").read_text()
        if f"#define FLASH_SIZE_OVERRIDE {version * 65536:#x}" not in config.splitlines():
            raise ValueError("Patched Flash size does not match the selected variant")
        subprocess.run(["make", "-C", "libopencm3", "AR=arm-none-eabi-gcc-ar",
                        "CFLAGS=-flto -g", "TARGETS=stm32/f1", "-j2"], cwd=tree, check=True)
        subprocess.run(["make", "-C", "src", "TARGET=BLUEPILL", "-j2"], cwd=tree, check=True)
        data = (tree / "src/dapboot.bin").read_bytes()
        validate(data, version)
        return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rebuild", type=Path, metavar="NEW_DIRECTORY",
                        help="Build both variants into a new directory outside the source tree")
    parser.add_argument("--require-match", action="store_true",
                        help="Fail if either rebuild differs from the checked-in binary")
    args = parser.parse_args()
    reference = checked_images()
    print("Both distributed DFU images passed digest, vector and interface checks")
    if args.rebuild is None:
        if args.require_match:
            parser.error("--require-match requires --rebuild")
        return
    out = args.rebuild.resolve()
    if out.is_relative_to(BOOT.parents[2]):
        parser.error("Choose an output directory outside the repository")
    built = {v: rebuild(v) for v in VARIANTS}
    out.mkdir()
    sums = []
    for version, data in built.items():
        name = f"misty-bridge-bootloader{VARIANTS[version]}.bin"
        with (out / name).open("xb") as f:
            f.write(data)
        status = "identical" if data == reference[version] else "DIFFERS from distributed image"
        print(f"{name} ({len(data)} bytes) {status}")
        sums.append(f"{hashlib.sha256(data).hexdigest()}  {name}\n")
    with (out / "SHA256SUMS").open("x", encoding="ascii") as f:
        f.writelines(sums)
    if args.require_match and built != reference:
        raise SystemExit("Bootloader reproduction failed")


if __name__ == "__main__":
    main()
