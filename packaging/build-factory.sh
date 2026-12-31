#!/usr/bin/env bash
set -euo pipefail

elf=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")

for file in misty-bridge-factory-128.hex misty-bridge-bootloader-128.bin; do
    dest="$out/$file"
    if [[ -L "$dest" || "$dest" -ef "$elf" || ( -e "$dest" && ! -f "$dest" ) ]]; then
        echo "Expected a separate regular output file for $file" >&2
        exit 2
    fi
done

cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

bash firmware/stm32f103/flash.sh \
    --export "$work/application.bin" "$elf"

python3 -B - "$work" <<'PY'
from pathlib import Path
import sys
import subprocess
sys.path.insert(0, str(Path.cwd() / "tools"))
from bootloader import checked_images, verify_factory_layout

work = Path(sys.argv[1])
b = checked_images()[2]
a = (work / "application.bin").read_bytes()
if not 8 <= len(a) <= 122880:
    sys.exit("Invalid factory image size")

(work / "misty-bridge-bootloader-128.bin").write_bytes(b)
factory = b.ljust(8192, b"\xff") + a
(work / "factory.bin").write_bytes(factory)
subprocess.run(["arm-none-eabi-objcopy", "-I", "binary", "-O", "ihex",
                "--change-addresses", "0x08000000", work / "factory.bin",
                work / "factory.hex"], check=True)
verify_factory_layout(work / "factory.hex", len(factory))
PY

arm-none-eabi-objcopy -I ihex -O binary \
    "$work/factory.hex" "$work/verified.bin"

cmp "$work/factory.bin" "$work/verified.bin"

install -T -m644 "$work/factory.hex" \
    "$out/misty-bridge-factory-128.hex"

install -T -m644 "$work/misty-bridge-bootloader-128.bin" "$out/misty-bridge-bootloader-128.bin"

echo "Factory image verified"
