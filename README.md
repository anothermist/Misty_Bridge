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
Firmware 0.0.301 requires a verified 128 KiB flash device
and a compatible Misty bootloader.

Standard 64 KiB devices cannot accommodate the current firmware.

## Linux installation

Packages for x86_64 and ARM64 are built against Debian 13 (Trixie).
Supported targets: Debian 13 / Armbian with a compatible userspace, and
current Arch Linux / Arch Linux ARM with glibc 2.41 or newer.

Download and run the installer as your regular user after a release is published:

```sh
curl -fsSL https://raw.githubusercontent.com/anothermist/Misty_Bridge/main/packaging/install.sh -o /tmp/misty-bridge-install.sh
bash /tmp/misty-bridge-install.sh
```

Update using `misty-bridge-update`. The installer uses GitHub Releases,
including pre-releases, verifies SHA256, and uses the native package manager.
Configuration is stored in `~/.config/Misty/Bridge/` and retained on updates.
Reconnect the controller after installation to apply the USB access rule.
Start Misty Bridge from the application menu. A graphical session is required.
No separate systemd service is installed.

## Release builds

Run **Linux packages** in GitHub Actions to test both architectures.
A version tag matching `desktop/Cargo.toml` triggers publication of the packages
and STM32F103 firmware ELF. Firmware updates are manual; they are not flashed
by the desktop package updater.

## License

Misty Bridge is licensed under GPL-3.0-only.

Third-party components retain their respective licenses.
See [license notices](packaging/licenses/) for details.

The STM32 bootloader includes DAPBoot and libopencm3 sources,
patches and independently verified reproducible build instructions.

See [bootloader documentation](firmware/bootloader/stm32f103/README.md).

## Development status

Misty Bridge is currently in Alpha development.
Hardware compatibility and functionality are still being expanded.
