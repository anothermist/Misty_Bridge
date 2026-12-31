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
if [[ -n "$export_path" ]] && { [[ "$export_path" -ef "$elf" || -L "$export_path" ]] ||
    [[ -e "$export_path" && ! -f "$export_path" ]]; }; then
    echo "ERROR: Export requires a separate regular file" >&2
    exit 2
fi

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
image="$tmp/firmware.bin"

# Validate the exact input snapshot used for export, including holes that
# objcopy would otherwise silently fill with erased Flash bytes.
export LC_ALL=C
cp -- "$elf" "$tmp/input.elf"
python3 - "$tmp/input.elf" "$image" <<'PYELF'
from pathlib import Path
import re
import struct
import subprocess
import sys

elf, image = map(Path, sys.argv[1:])
info = subprocess.check_output(["arm-none-eabi-objdump", "-f", "-h", elf], text=True)
entry = re.search(r"^start address (0x[0-9a-f]+)$", info, re.M)
if not entry or "file format elf32-littlearm" not in info or "EXEC_P" not in info:
    sys.exit("Expected an ARM executable")

def add_range(ranges, start, size, low, high):
    end = start + size
    if not low <= start < end <= high:
        sys.exit(f"Invalid address range for {name}")
    if any(start < b and a < end for a, b in ranges):
        sys.exit(f"Overlapping address range for {name}")
    ranges.append((start, end))

flash, ram, sections = [], [], {}
rows = info.splitlines()
for index, row in enumerate(rows):
    fields = row.split()
    if len(fields) < 6 or not fields[0].isdigit():
        continue
    name = fields[1]
    size, vma, lma = (int(x, 16) for x in fields[2:5])
    flags = set(rows[index + 1].strip().split(", "))
    if not size or "ALLOC" not in flags:
        continue
    if name in sections:
        sys.exit(f"Duplicate section {name}")
    sections[name] = (vma, vma + size)
    if name in (".data", ".bss", ".uninit"):
        add_range(ram, vma, size, 0x20000000, 0x20005000)
        if name != ".data":
            if "LOAD" in flags:
                sys.exit(f"Unexpected load data in {name}")
            continue
    elif name not in (".vector_table", ".text", ".rodata") or vma != lma:
        sys.exit(f"Unexpected allocated section or virtual address for {name}")
    if not {"CONTENTS", "LOAD"} <= flags or (name == ".text" and "CODE" not in flags):
        sys.exit(f"Invalid load flags for {name}")
    add_range(flash, lma, size, 0x08002000, 0x08020000)

base, end = sections.get(".vector_table", (0, 0))
if base != 0x08002000 or end - base < 8:
    sys.exit("Invalid vector table")
code, code_end = sections.get(".text", (0, 0))
pc = int(entry[1], 16) & ~1
if not code <= pc < code_end:
    sys.exit("Entry point outside executable code")

subprocess.run(["arm-none-eabi-objcopy", "-O", "binary", "--gap-fill", "0xff",
                "-j", ".vector_table", "-j", ".text", "-j", ".rodata", "-j", ".data",
                elf, image], check=True)
data = image.read_bytes()
if len(data) != max(end for _, end in flash) - base or len(data) % 2:
    sys.exit("Invalid firmware image length")
stack, reset = struct.unpack_from("<II", data)
static_end = max((end for _, end in ram), default=0x20000000)
if stack % 8 or not static_end < stack <= 0x20005000:
    sys.exit("Invalid initial stack or overlap with static RAM")
if reset != pc | 1:
    sys.exit("Invalid reset handler")
PYELF

size=$(stat -c%s "$image")
echo "Firmware: $size / 122880 bytes"

if [[ -n "$export_path" ]]; then
    install -m 644 -T -- "$image" "$export_path"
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
