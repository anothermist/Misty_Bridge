"""Exercise export, factory round trip and invalid ELFs without hardware."""
from pathlib import Path
import os
import struct
import subprocess
import sys
import tempfile

from bootloader import checked_images, validate, verify_factory_layout

ROOT = Path(__file__).resolve().parents[1]
FLASH = ROOT / "firmware/stm32f103/flash.sh"
FACTORY = ROOT / "packaging/build-factory.sh"
BOOT = ROOT / "firmware/bootloader/stm32f103/misty-bridge-bootloader-128.bin"


def check(elf, work):
    boots = checked_images()
    wrong_id = boots[2].replace(bytes.fromhex("091242db"), bytes.fromhex("091243db"))
    for wrong in (wrong_id, boots[1], boots[2][:-1], bytes(8) + boots[2][8:],
                  boots[2] + b"Misty Bridge STM32F103 DFU v1\0"):
        try:
            validate(wrong, 2)
        except ValueError:
            continue
        raise ValueError("Invalid DFU v2 bootloader accepted")
    marker = work / "called"
    stub = work / "openocd"
    stub.write_text('#!/bin/sh\ntouch "$MARKER"\nexit 1\n')
    stub.chmod(0o700)
    env = dict(os.environ, PATH=f"{work}:{os.environ['PATH']}",
               MARKER=str(marker), PYTHONOPTIMIZE="1")

    def run(*args, reject=False):
        result = subprocess.run(args, env=env, cwd=work, capture_output=True, text=True)
        if marker.exists() or (result.returncode == 0) == reject:
            raise RuntimeError((args, result.returncode, result.stderr))

    app, factory = work / "app.bin", work / "factory.bin"
    run("bash", FLASH, "--export", app, elf)
    run("bash", FACTORY, elf, work)
    if (work / BOOT.name).read_bytes() != boots[2]:
        raise ValueError("Packaged bootloader changed")
    run("arm-none-eabi-objcopy", "-I", "ihex", "-O", "binary",
        work / "misty-bridge-factory-128.hex", factory)
    if factory.read_bytes() != BOOT.read_bytes().ljust(8192, b"\xff") + app.read_bytes():
        raise ValueError("Factory image mismatch")
    # An offset HEX still round-trips to exactly the same bytes.
    displaced = work / "displaced.hex"
    run("arm-none-eabi-objcopy", "-I", "binary", "-O", "ihex",
        "--change-addresses", "0x08002000", factory, displaced)
    relocated = work / "relocated.bin"
    run("arm-none-eabi-objcopy", "-I", "ihex", "-O", "binary", displaced, relocated)
    if relocated.read_bytes() != factory.read_bytes():
        raise ValueError("Invalid test fixture")
    wrong_origin = work / "wrong-origin.hex"
    run("arm-none-eabi-objcopy", "-I", "ihex", "-O", "ihex",
        "--set-start", "0x08000000", displaced, wrong_origin)
    length = factory.stat().st_size
    for path, size in [(displaced, length), (wrong_origin, length),
                       (work / "misty-bridge-factory-128.hex", length - 1)]:
        try:
            verify_factory_layout(path, size)
        except ValueError:
            continue
        raise ValueError("Invalid HEX layout accepted")
    for name in (BOOT.name, "misty-bridge-factory-128.hex"):
        same = work / name
        same.write_bytes(elf.read_bytes())
        run("bash", FACTORY, same, work, reject=True)
        if same.read_bytes() != elf.read_bytes():
            raise ValueError("Factory packaging damaged the source ELF")
    run("bash", FLASH, "--export", "", elf, reject=True)
    bad, vector = work / "bad.elf", work / "vector"
    run("arm-none-eabi-objcopy", "--dump-section", f".vector_table={vector}", elf, bad)
    initial = vector.read_bytes()
    for offset, value in [(0, 0), (0, 0x20000020), (0, 0x20005004), (0, 0x20006000),
                          (4, 0x08002008), (4, 0x08000001), (4, 0x08002009)]:
        data = bytearray(initial)
        struct.pack_into("<I", data, offset, value)
        vector.write_bytes(data)
        run("arm-none-eabi-objcopy", "--update-section", f".vector_table={vector}", elf, bad)
        run("bash", FLASH, "--check", bad, reject=True)
    run("arm-none-eabi-objcopy", "--remove-section", ".vector_table", elf, bad)
    run("bash", FLASH, "--check", bad, reject=True)
    for arg in ("--remove-section=.text", "--change-section-vma=.bss=0x20006000",
                "--set-section-flags=.text=alloc,load,readonly,data,contents"):
        run("arm-none-eabi-objcopy", arg, elf, bad)
        run("bash", FLASH, "--check", bad, reject=True)
    # Never point a negative export test at the original build artifact.
    bad.write_bytes(elf.read_bytes())
    run("bash", FLASH, "--export", bad, bad, reject=True)
    link = work / "link"
    link.symlink_to(bad)
    run("bash", FLASH, "--export", link, elf, reject=True)
    if bad.read_bytes() != elf.read_bytes():
        raise ValueError("Export damaged its source")
    print("Validated export, factory round trip and 24 invalid cases without OpenOCD")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        check(Path(sys.argv[1]).resolve(strict=True), Path(folder))
