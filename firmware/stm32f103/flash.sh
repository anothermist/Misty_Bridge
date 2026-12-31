#!/usr/bin/env bash
set -euo pipefail

check_only=false
export_path=""

if [[ "${1:-}" == "--export" ]]; then
    [[ $# -eq 3 && -n "$2" && ! -d "$2" ]] || exit 2
    export_path="$2"
    shift 2
fi

if [[ "${1:-}" == "--check" ]]; then
    [[ $# -eq 2 ]] || exit 2
    check_only=true
    shift
fi

[[ $# -eq 1 && -f "$1" ]]

elf=$(realpath -- "$1")
address=$(arm-none-eabi-objdump -h "$elf" |
    awk '$2 == ".vector_table" {print $5}')

if [[ "$address" != "08002000" ]]; then
    echo "ERROR: Invalid firmware address: $address" >&2
    exit 1
fi

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

image="$tmp/firmware.bin"

# Check sections before objcopy can materialize a large address gap.
export LC_ALL=C
python3 - "$elf" <<'PYELF'
import subprocess,sys
def inspect(*args):
    return subprocess.check_output(["arm-none-eabi-objdump", *args, sys.argv[1]], text=True)
ranges = []
for row in inspect("-h").splitlines():
    fields = row.split()
    if len(fields) < 6 or not fields[0].isdigit() or fields[1] not in (".vector_table",".text",".rodata",".data"):
        continue
    size, vma, lma = (int(x,16) for x in fields[2:5])
    if not size:
        continue
    if fields[1] == ".vector_table" and (vma != 0x08002000 or size < 8):
        sys.exit("Invalid vector table")
    if not (0x08002000 <= lma < lma+size <= 0x08020000):
        sys.exit("Invalid load range")
    if fields[1] == ".data":
        if not (0x20000000 <= vma < vma+size <= 0x20005000):
            sys.exit("Invalid RAM data range")
    elif vma != lma:
        sys.exit("Unexpected virtual address")
    if any(lma < end and start < lma+size for start,end in ranges):
        sys.exit("Overlapping load ranges")
    ranges.append((lma,lma+size))
PYELF

arm-none-eabi-objcopy -O binary --gap-fill 0xff \
    -j .vector_table -j .text -j .rodata -j .data \
    "$elf" "$image"

size=$(stat -c%s "$image")
echo "Firmware: $size / 122880 bytes"

if (( size < 8 || size > 122880 )); then
    echo "ERROR: Invalid firmware size" >&2
    exit 1
fi

python3 - "$image" "$elf" <<'PYVECTOR'
from pathlib import Path
import struct, subprocess, sys
image = Path(sys.argv[1]).read_bytes()
stack, reset = struct.unpack_from("<II", image)
entry = int(subprocess.check_output(["arm-none-eabi-objdump", "-f", sys.argv[2]],
                                    text=True).split("start address ")[1].split()[0], 16)
if len(image) % 2 or stack % 8 or not 0x20000000 < stack <= 0x20005000:
    sys.exit("Invalid image alignment or initial stack")
if not reset & 1 or (entry | 1) != reset or not 0x08002008 <= reset < 0x08002000 + len(image):
    sys.exit("Invalid reset handler")
PYVECTOR

if [[ -n "$export_path" ]]; then
    install -m 644 -- "$image" "$export_path"
    exit 0
fi

if $check_only; then
    exit 0
fi

flash_options=()
guard_options=()

if (( size > 57344 )); then
    flash_options=(-c "set FLASH_SIZE 0x20000")
    guard_options=(-c 'set uid [read_memory 0x1FFFF7E8 32 3]; if {[lindex $uid 0] != 0x0674FF51 || [lindex $uid 1] != 0x56517049 || [lindex $uid 2] != 0x87241231} {error "128 KiB Flash not verified for this controller"}')
fi

case "${MISTY_DEBUG_ADAPTER:-stlink}" in
    stlink) adapter=(-f interface/stlink.cfg) ;;
    jlink) adapter=(-f interface/jlink.cfg -c "transport select swd") ;;
    *) echo "ERROR: Unsupported debug adapter" >&2; exit 1 ;;
esac

openocd \
    "${adapter[@]}" \
    "${flash_options[@]}" \
    -f target/stm32f1x.cfg \
    -c "adapter speed 1000; init; reset halt" \
    "${guard_options[@]}" \
    -c "flash write_image erase {$image} 0x08002000 bin" \
    -c "verify_image {$image} 0x08002000 bin" \
    -c "reset run; shutdown"
