#!/usr/bin/env bash
set -euo pipefail

check_only=false
export_path=""

if [[ "${1:-}" == "--export" ]]; then
    export_path="$2"
    shift 2
fi

if [[ "${1:-}" == "--check" ]]; then
    check_only=true
    shift
fi

[[ $# -eq 1 && -f "$1" ]]

elf="$1"
address=$(arm-none-eabi-objdump -h "$elf" |
    awk '$2 == ".vector_table" {print $5}')

if [[ "$address" != "08002000" ]]; then
    echo "ERROR: Invalid firmware address: $address" >&2
    exit 1
fi

tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

image="$tmp/firmware.bin"

arm-none-eabi-objcopy -O binary --gap-fill 0xff \
    -j .vector_table -j .text -j .rodata -j .data \
    "$elf" "$image"

size=$(stat -c%s "$image")
echo "Firmware: $size / 122880 bytes"

if (( size < 8 || size > 122880 )); then
    echo "ERROR: Invalid firmware size" >&2
    exit 1
fi

if [[ -n "$export_path" ]]; then
    install -m 644 "$image" "$export_path"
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
