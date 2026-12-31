# Engineering plan

Retain desktop 0.0.5, firmware 0.0.4, existing launch modes, x86_64 and aarch64, DEB, Arch, BIN, ELF, HEX and SHA256SUMS. No automatic flashing, release, version bump or force push.

## Next work in priority order

1. **Before any hardware change** confirm the actual board UID, Flash size and recovery path. Follow H10 and the [bench checklist](../hardware/STM32F103.md) on a spare. The archived bootloader can accept a partial application. Do not change the allowlist from nominal chip markings.
2. **Transport and timing** measure USB stalls, DTR loss, HID key release, UART mirroring, RF1/RF2 independence, IR, slow LCD refresh and I2C fault latency. Measure peak stack usage. Track H3, H12 and H17.
3. **Persistent data** verify restore and recovery on disposable EEPROM, RTC rollover and sensor sampling. Reconcile geometry across code paths before supporting another device size.
4. **Desktop and packaging** check tray, windows, permissions and real package installation in clean supported Linux sessions. Verify the cross-built release on native AArch64 and run the pinned CI matrix on both architectures without publishing.
5. **Provenance and maintenance** reproduce both distributed BIN files with the documented toolchain. Retain the checked-in reference files until then. Keep further architecture changes small and covered by tests.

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

- [x] Severity and qualification review

- [x] Native release and combined package checks

- [x] Offline distribution consistency check

- [x] Independent archive recovery

- [x] Verified release profiles for x86_64 and AArch64


## Release 0.0.6 — 2026-12-31

Prepare v0.0.6 publication and verify both Linux architectures.
Complete physical RF, IR, scheduling and long-duration tests.
