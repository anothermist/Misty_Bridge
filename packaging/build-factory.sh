#!/usr/bin/env bash
set -euo pipefail

elf=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")

cd "$(dirname "$0")/.."

boot="$PWD/firmware/bootloader/stm32f103"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

(cd "$boot"; sha256sum -c SHA256SUMS)

bash firmware/stm32f103/flash.sh \
    --export "$work/application.bin" "$elf"

python3 - "$boot" "$work" <<'PY'
from pathlib import Path
import struct
import sys

boot, work = map(Path, sys.argv[1:])

b = (boot / "misty-bridge-bootloader-128.bin").read_bytes()
a = (work / "application.bin").read_bytes()

if not 8 <= len(b) <= 8192 or not 8 <= len(a) <= 122880:
    sys.exit("Invalid factory image size")
stack, reset = struct.unpack_from("<II", b)
if not (0x20000000 < stack <= 0x20005000 and stack % 8 == 0
        and reset & 1 and 0x08000008 <= reset < 0x08000000 + len(b)):
    sys.exit("Invalid bootloader vectors")

(work / "factory.bin").write_bytes(
    b.ljust(8192, b"\xff") + a
)
PY

arm-none-eabi-objcopy -I binary -O ihex \
    --change-addresses 0x08000000 \
    "$work/factory.bin" "$work/factory.hex"

arm-none-eabi-objcopy -I ihex -O binary \
    "$work/factory.hex" "$work/verified.bin"

cmp "$work/factory.bin" "$work/verified.bin"

install -m644 "$work/factory.hex" \
    "$out/misty-bridge-factory-128.hex"

install -m644 "$boot/misty-bridge-bootloader-128.bin" "$out/"

echo "Factory image verified"
