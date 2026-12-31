# Findings by severity

Critical C1: the desktop can automatically send BOOTLOADER for old firmware and start a download on discovering an idle compatible DFU device. Review both branches immediately after Job::advance. Critical C2: RTC READ copies a two-byte weekday into a three-byte slice. Both need regression tests.
