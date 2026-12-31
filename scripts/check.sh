#!/usr/bin/env bash
# Run on (DESKTOP)
# Local software verification only. No cargo run, controller access or package installation.
set -euo pipefail
case "$#:${1-}" in
    0:) desktop=true ;;
    1:--firmware-only) desktop=false ;;
    *) echo 'Usage: bash scripts/check.sh [--firmware-only]' >&2; exit 2 ;;
esac

cd "$(dirname -- "$0")/.."
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export PYTHONDONTWRITEBYTECODE=1
for script in scripts/check.sh firmware/stm32f103/flash.sh packaging/*.sh; do
    bash -n "$script"
done

rustc --edition 2024 --test firmware/stm32f103/tests/host.rs -o "$work/firmware-tests"
"$work/firmware-tests"
python3 -O tools/test_eeprom.py
python3 tools/test_hardware.py
python3 tools/bootloader.py

# Resolve relative paths before entering the MCU crate for its .cargo/config.toml.
target=$(realpath -m -- "${CARGO_TARGET_DIR:-firmware/stm32f103/target}")
(
    cd firmware/stm32f103
    cargo build --release --locked --target-dir "$target"
)
elf="$target/thumbv7m-none-eabi/release/misty-bridge-stm32f103"
arm-none-eabi-size "$elf"
bash firmware/stm32f103/flash.sh --check "$elf"
python3 -O tools/test_firmware.py "$elf"

if "$desktop"; then
    python3 tools/test_installer.py
    python3 tools/test_release.py
    # Match the lightweight CI test profile. Leave release profiles untouched.
    CARGO_PROFILE_TEST_OPT_LEVEL=0 CARGO_PROFILE_TEST_DEBUG=0 \
        CARGO_PROFILE_TEST_LTO=false CARGO_PROFILE_TEST_CODEGEN_UNITS=32 \
        cargo test --manifest-path desktop/Cargo.toml --locked -j 2
fi
