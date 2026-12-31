#!/usr/bin/env bash
set -euo pipefail

elf=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")

cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

bash firmware/stm32f103/flash.sh \
    --export "$work/application.bin" "$elf"

python3 -B - "$work" <<'PY'
from pathlib import Path
import sys
sys.path.insert(0, str(Path.cwd() / "tools"))
from bootloader import checked_images

work = Path(sys.argv[1])
b = checked_images()[2]
a = (work / "application.bin").read_bytes()
if not 8 <= len(a) <= 122880:
    sys.exit("Invalid factory image size")

(work / "misty-bridge-bootloader-128.bin").write_bytes(b)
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

install -m644 "$work/misty-bridge-bootloader-128.bin" "$out/"

echo "Factory image verified"
