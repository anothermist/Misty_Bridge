# Misty Bridge

Modular Rust-based hardware bridges for Home Assistant,
supporting multiple microcontrollers and communication transports.

## Features

- Automatic USB controller discovery and serial communication.
- Home Assistant integration and configurable device controls.
- 315/433 MHz RF and infrared control.
- Scripts, macros, schedules and alarm integration.
- OpenAI-compatible local AI endpoints and chat.
- System tray controls, configurable icons and sounds.
- LCD telemetry, RTC, EEPROM and BME280 sensor support.

## Hardware

The current firmware targets STM32F103 controllers.
Firmware 0.0.4 requires a verified 128 KiB flash device
and a compatible Misty bootloader.

Standard 64 KiB devices cannot accommodate the current firmware.
See the [pin map and manual qualification plan](hardware/STM32F103.md)
for the 8 KiB bootloader reservation, supported peripherals and recovery limits.
External CDC terminals must assert DTR.

### Controller updates

Discovery leaves the firmware unchanged. On the Peripherals page select
**Update** on the intended controller or **Recover** on its compatible DFU device.
Verify the identity before selecting **Confirm** on the same row. Allow at least
500 ms between clicks and confirm within 8 seconds. A page change, an EEPROM
operation or an update clears the pending confirmation.

Keep power and USB connected through application verification. A power cut
during programming can leave a partial application that passes the bootloader's
initial stack check. The current bootloader has no rollback slot. Prepare a
board-specific forced DFU or SWD recovery path first.

## Linux installation

Packages for x86_64 and ARM64 are built against Debian 13 (Trixie).
Supported targets: Debian 13 / Armbian with a compatible userspace, and
current Arch Linux / Arch Linux ARM with glibc 2.41 or newer.

Download and run the installer as your regular user after a release is published:

```sh
# Run on (DESKTOP)
curl -fsSL https://raw.githubusercontent.com/anothermist/Misty_Bridge/main/packaging/install.sh -o /tmp/misty-bridge-install.sh
bash /tmp/misty-bridge-install.sh
```

Update using `misty-bridge-update`. The installer uses GitHub Releases,
including pre-releases, verifies SHA256, and uses the native package manager.
Configuration is stored in `~/.config/Misty/Bridge/` and retained on updates.
Reconnect the controller after installation to apply the USB access rule.
Start Misty Bridge from the application menu. A graphical session is required.
No separate systemd service is installed.

## Software verification

Use Rust with the `thumbv7m-none-eabi` target, ARM bare-metal binutils,
Bash, standard Linux utilities and Python 3.11 or later. The full suite
also requires the [desktop build dependencies](.github/workflows/linux-release.yml).
Run from the repository root. Set `CARGO_NET_OFFLINE=true` if the locked
dependencies are cached and no network access is desired.

```sh
# Run on (DESKTOP)
bash scripts/check.sh
```

Use `bash scripts/check.sh --firmware-only` for the portable Rust tests,
EEPROM and pin checks, both bootloader images, the optimized MCU build,
ELF validation and factory HEX round trip. The full command also exercises
the installer with stubs, release checks, desktop logic and Slint interactions.
It leaves Cargo outputs in the standard target directories or `CARGO_TARGET_DIR`.
These commands neither install packages nor flash a device.
Avoid `cargo run` in the firmware crate because its runner programs hardware.

## Release builds

Run **Linux packages** manually in GitHub Actions to build both architectures
without publication. Only a matching eligible version tag push can publish.
The release contains DEB and Arch packages for both architectures, the v2
bootloader BIN, the application ELF, factory HEX and a combined SHA256SUMS.
The desktop package updater leaves the controller firmware unchanged.

To verify a local build of 0.0.5, collect the seven assets and the three
per-job manifests (`SHA256SUMS-x86_64`, `SHA256SUMS-aarch64`,
`SHA256SUMS-firmware`) in `dist/`. The combined `SHA256SUMS` is optional.
Use a clean directory and trusted build outputs from this checkout. The
check requires `dpkg-deb`, `bsdtar`, `readelf` and ARM binutils.

```sh
# Run on (DESKTOP)
bash packaging/check-distribution.sh dist v0.0.5
```

This compares the extracted files in both package formats, checks the
embedded firmware against the application ELF for both architectures and
reconstructs the factory payload. It works on a temporary snapshot.
It does not establish publisher authenticity or replace board testing.

## License

Original project materials are distributed under the [Misty Public License 1.0](LICENSE).

**No Anthropic, No Claude.** Use of covered materials with Anthropic products, models and services, including Claude Code and third-party integrations, is prohibited.

Third-party components retain their respective licenses. Previously granted rights remain unaffected.

Slint-derived styles, vendored components and the bootloader retain their original license notices. See also [GPL-3.0](LICENSES/GPL-3.0-only.txt).

Third-party components retain their respective licenses.
See [license notices](packaging/licenses/) for details.

The STM32 bootloader includes DAPBoot and libopencm3 sources,
patches and independently verified reproducible build instructions.

See [bootloader documentation](firmware/bootloader/stm32f103/README.md).

## Development status

Misty Bridge is currently in Alpha development.
Hardware compatibility and functionality are still being expanded.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev/)
