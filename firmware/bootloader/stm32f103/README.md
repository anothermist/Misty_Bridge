# Misty Bridge STM32F103 Bootloader

Based on DAPBoot and libopencm3.

## Source revisions

- DAPBoot: 8a1f099f6e43ce292eee3a326bd810b7e55f198f
- libopencm3: 2c89ba385cb9a9ccedfaa26d05da1680ec5de22a

Complete upstream sources are included in dapboot-source.tar.gz.

## Verified toolchain

- ARM GCC 16.2.0
- ARM Binutils 2.47
- Newlib 4.6.0.20260123

## Reproducible build

Extract the source archive into a separate directory for each variant.

Apply dapboot.patch for 64 KiB or dapboot-128.patch for 128 KiB.

From the extracted dapboot directory:

    make -C libopencm3 AR=arm-none-eabi-gcc-ar CFLAGS="-flto -g" TARGETS=stm32/f1 -j2
    make -C src TARGET=BLUEPILL -j2

The resulting binary is src/dapboot.bin.

Both variants were verified byte-for-byte against the distributed
binaries on 2026-12-15.

## Licensing

See LICENSE and the original license files in the source archive.

## Offline verification

From the repository root, run the following with Python 3.12 or newer, GNU Make,
patch and the ARM bare-metal toolchain. The first command only checks the two
distributed images. The second extracts a fresh source tree per variant,
checks the configured Flash size and builds into a new, separate directory.

```bash
# Run on (DESKTOP)
set -eu
python3 -B tools/bootloader.py
build_root=$(mktemp -d)
python3 -B tools/bootloader.py --rebuild "$build_root/images" --require-match
(cd "$build_root/images" && sha256sum -c SHA256SUMS)
```

With `--require-match`, a binary difference returns a failure even if the
vector and interface checks pass. A different compiler or C library can
change the binaries. The factory builder always consumes the verified
distributed v2 image. Neither command connects to a device.
