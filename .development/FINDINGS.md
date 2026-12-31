# Findings by severity

Critical C1: the desktop can automatically send BOOTLOADER for old firmware and start a download on discovering an idle compatible DFU device. Review both branches immediately after Job::advance. Critical C2: RTC READ copies a two-byte weekday into a three-byte slice. Both need regression tests.

Critical C2 fixed. Run the weekday test on all seven days. Three-letter wire names are independent of the two-letter alarm and LCD labels. Medium M1 fixed. Invalid 12-hour readings no longer wrap into valid times. BME samples missed during an EEPROM lease no longer accumulate.

High H1 fixed. An empty --export argument could enter the hardware path. Invalid vectors, load addresses, overlapping sections, invalid reset entry and alignment are now rejected. Factory validation stays active under python -O. Use python3 tools/test_firmware.py with the release ELF.
