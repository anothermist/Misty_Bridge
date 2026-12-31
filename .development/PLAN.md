# Engineering plan

Retain desktop 0.0.5, firmware 0.0.4, existing launch modes, x86_64 and aarch64, DEB, Arch, BIN, ELF, HEX and SHA256SUMS. No automatic flashing, release, version bump or force push.

1. Critical failures, manual DFU and image safety.
2. USB and UART recovery, Embassy timing, RF independence and SRAM.
3. EEPROM recovery, atomic storage, RF previews and Slint.
4. Automated tests, build outputs, packaging and release safeguards.
5. Separate hardware qualification.

## Verified stages

- [x] Recovered baseline

- [x] RTC response and sensor cadence

- [x] Offline firmware image validation

- [x] Manual DFU and per-controller recovery

- [x] NEC capture and cooperative SPI writes

- [x] USB and UART session framing

- [x] Desktop transport recovery

- [x] EEPROM session, lease and recovery

- [x] Offline EEPROM migration

- [x] Installer checks

- [x] Hardware map and DAPBoot source review

- [x] Atomic storage and controller exclusions

- [x] Disconnect handling and long-running RF

- [x] Package staging and release gates

- [x] Independent action and script previews

- [x] Camera error recovery and decoding

- [x] ELF integrity and source preservation

- [x] Recovery when a port stays open but stops responding

- [x] Slint DFU interaction and rendering

- [x] EEPROM page validation and simulated controller

- [x] DFU variant validation and offline rebuilds

- [x] Strict release manifest

- [x] Local verification and operator instructions

- [x] Interrupted EEPROM dump recognition

- [x] Installer revision and tag consistency

- [x] AArch64 application, packages and isolated startup

- [x] Absolute factory image addresses

- [x] USB identity and Flash capacity consistency
