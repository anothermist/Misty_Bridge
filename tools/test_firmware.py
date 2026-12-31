"""Exercise export, factory round trip and invalid ELFs without hardware."""
from pathlib import Path
import os
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FLASH = ROOT / "firmware/stm32f103/flash.sh"
FACTORY = ROOT / "packaging/build-factory.sh"
BOOT = ROOT / "firmware/bootloader/stm32f103/misty-bridge-bootloader-128.bin"


def check(elf, work):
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
    run("arm-none-eabi-objcopy", "-I", "ihex", "-O", "binary",
        work / "misty-bridge-factory-128.hex", factory)
    if factory.read_bytes() != BOOT.read_bytes().ljust(8192, b"\xff") + app.read_bytes():
        raise ValueError("Factory image mismatch")
    run("bash", FLASH, "--export", "", elf, reject=True)
    bad, vector = work / "bad.elf", work / "vector"
    run("arm-none-eabi-objcopy", "--dump-section", f".vector_table={vector}", elf, bad)
    initial = vector.read_bytes()
    for offset, value in [(0, 0), (0, 0x20005004), (0, 0x20006000),
                          (4, 0x08002008), (4, 0x08000001), (4, 0x08002009)]:
        data = bytearray(initial)
        struct.pack_into("<I", data, offset, value)
        vector.write_bytes(data)
        run("arm-none-eabi-objcopy", "--update-section", f".vector_table={vector}", elf, bad)
        run("bash", FLASH, "--check", bad, reject=True)
    run("arm-none-eabi-objcopy", "--remove-section", ".vector_table", elf, bad)
    run("bash", FLASH, "--check", bad, reject=True)
    print("Validated export, factory round trip and 8 invalid cases without OpenOCD")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        check(Path(sys.argv[1]).resolve(strict=True), Path(folder))
