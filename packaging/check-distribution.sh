#!/usr/bin/env bash
# Run on (DESKTOP)
# Verify trusted local build outputs without executing, installing or publishing them.
set -euo pipefail
if (( $# != 2 )) || [[ ! -d "$1" ]]; then
    echo 'Usage: bash packaging/check-distribution.sh STAGING_DIRECTORY TAG' >&2
    exit 2
fi
source_dir=$(realpath -e -- "$1")
cd "$(dirname -- "$0")/.."
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

# Work on a private snapshot. Never overwrite the caller's SHA256SUMS.
stage="$work/stage"
mkdir "$stage"
shopt -s dotglob nullglob
files=("$source_dir"/*)
if (( ${#files[@]} != 10 && ${#files[@]} != 11 )); then
    echo 'Expected seven assets, three job manifests and optionally SHA256SUMS' >&2
    exit 1
fi
for file in "${files[@]}"; do
    [[ -f "$file" && ! -L "$file" ]] || { echo 'Expected regular files' >&2; exit 1; }
    cp -- "$file" "$stage/"
done
if [[ -f "$stage/SHA256SUMS" ]]; then
    mv -- "$stage/SHA256SUMS" "$work/existing"
fi
python3 -B packaging/verify_release.py "$stage" "$2"
if [[ -f "$work/existing" ]]; then
    cmp "$stage/SHA256SUMS" "$work/existing"
fi

bash firmware/stm32f103/flash.sh --export "$work/app.bin" "$stage/misty-bridge-stm32f103.elf"
python3 -B - "$stage" "$work/app.bin" <<'PY'
from pathlib import Path
import subprocess
import sys
sys.path.insert(0, str(Path.cwd() / 'tools'))
from bootloader import checked_images, verify_factory_layout

stage, app = map(Path, sys.argv[1:])
boot = checked_images()[2]
if (stage / 'misty-bridge-bootloader-128.bin').read_bytes() != boot:
    sys.exit('Packaged bootloader differs from the verified v2 image')
expected = boot.ljust(8192, b'\xff') + app.read_bytes()
factory = stage / 'misty-bridge-factory-128.hex'
verify_factory_layout(factory, len(expected))
raw = app.with_name('factory.bin')
subprocess.run(['arm-none-eabi-objcopy', '-I', 'ihex', '-O', 'binary', factory, raw], check=True)
if raw.read_bytes() != expected:
    sys.exit('Factory image differs from the packaged bootloader or application')
PY

for arch in x86_64 aarch64; do
    bash packaging/check-linux.sh "$stage" "$arch" "$work/app.bin"
done
echo 'Both desktop binaries, bootloader, application ELF and factory HEX match'
