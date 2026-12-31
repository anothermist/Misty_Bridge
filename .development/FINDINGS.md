# Findings by severity

Critical C1: the desktop can automatically send BOOTLOADER for old firmware and start a download on discovering an idle compatible DFU device. Review both branches immediately after Job::advance. Critical C2: RTC READ copies a two-byte weekday into a three-byte slice. Both need regression tests.

Critical C2 fixed. Run the weekday test on all seven days. Three-letter wire names are independent of the two-letter alarm and LCD labels. Medium M1 fixed. Invalid 12-hour readings no longer wrap into valid times. BME samples missed during an EEPROM lease no longer accumulate.

High H1 fixed. An empty --export argument could enter the hardware path. Invalid vectors, load addresses, overlapping sections, invalid reset entry and alignment are now rejected. Factory validation stays active under python -O. Use python3 tools/test_firmware.py with the release ELF.

Critical C1 fixed. Enumeration cannot start a job. Slint Update or Recover requires Confirm within eight seconds. The key binds the choice to the application session or DFU port and version. High H2 fixed. Duplicate identities and enumeration failures prevent starting a transfer. Capacity, vector table, identity and port are checked again before invoking the bounded updater. An EEPROM lock prevents a simultaneous handoff.

High H3 mitigated. A 52-row burst of 464 bytes per row at 4.5 MHz consumes at least 42.9 ms of wire time against a 5 ms RF sampling gap. Yield every 120 bytes while retaining chip select. Medium M2 fixed. NEC needs only 67 intervals and every accepted duration fits in eight bits. Saturate outliers to avoid wraparound.

High H4 fixed. TOUCH XY used a literal backslash-n, joining subsequent frames. Closing a CDC terminal could leave a partial command or queued reply for a new session. Discard stale replies after queue waits and reset on observed DTR loss. A single writer enforces a 500 ms limit. Desktop already asserts DTR. External terminal users must also assert it. Release the I2C lock before queueing a display color reply.

High H5 fixed. A truncated PRESS event must never fire on EOF. Discard partial, invalid UTF-8 and oversized lines and resume at the next complete line. Medium M3 fixed. Lost UART acknowledgments no longer grow tracking state without limit or cause a mirror feedback loop. Probe retries back off to 30 s after repeated loss.

High H6 fixed. Replug while the file chooser is open previously allowed a restore to a new session. Revalidate session, address and size after acquiring the gate. High H7 fixed. A retry after page zero was invalidated could replace the last complete backup with a partial image. Keep the rolling backup and skip identical writes. Medium M4 fixed. Invalid EEND could release the lease and a read error on EINFO looked like an unformatted device. Reject reset and DFU commands during leases.

High H8 fixed. A 4 KiB MB image with a damaged signature could enter the legacy converter and discard alarm data in the output. Refuse unknown MB versions and recognizable modern headers with corrupt magic. Medium M5 fixed. CSV export no longer includes samples after 2099 in the final partial block.

High H9 fixed. A valid digest could previously accompany a package with unexpected identity, architecture or a mismatched release path. Check unique names, exact URLs, HTTPS redirects and package headers. The manifest still depends on trust in the release publisher.

High H10 open. The bundled DAPBoot validate_application checks a stack mask. Power loss after page zero can leave a partial application that passes this check. Host-side validation cannot protect an interrupted erase. Use the recovery plan in hardware/STM32F103.md. A change to the boot protocol requires a separately qualified bootloader and a spare board. Low L1 addressed. RF assignments are now checked against both the desktop and documentation.

High H11 fixed. An unreadable exclusion list was silently treated as empty. Automatic connections now pause and retry on parse or read errors, while manual mode remains available. Medium M6 fixed. Shared temporary paths could truncate unrelated files or block saves after a crash. Use exclusive temporary files, permissions, file sync, rename and directory sync. A directory sync failure can occur after the new file is visible.

High H12 mitigated. Drop queued HID presses and pending IR repeats after observed DTR loss, attempt the matching HID release, discard disconnected UART fragments and revoke EEPROM access under the I2C lock. A replacement session cannot continue the previous lease. Medium M7 fixed. A 32-bit connection timer could trigger RF startup muting again after about 49.7 days. Keep a monotonic connection timestamp.

High H13 fixed. Manual dispatch at a tag could enter the publish job. Only a matching tag push can now publish, and artifact manifests are checked first. Medium M8 fixed. The Linux builder ignored CARGO_TARGET_DIR and could package a stale binary. Derive architecture from the ELF, reject missing native dependencies and compare both package trees. Local --stage-binary accepts a trusted build in an explicit non-release directory.

High H14 fixed. Testing RF actions or scripts previously wrote drafts to disk before execution, even on failure. Resolve once and dispatch the validated draft only on Test. Save and remove are explicit.

High H15 fixed. Mutable JSON indexing on non-object X-Detection headers could terminate the reader task. Deserialize a typed header and restart a stopped reader when visible. Medium M9 mitigated. A trickle of bytes could bypass the read timeout. Apply a 15-second assembly deadline and decode only the latest complete MJPEG frame per network read.

High H16 fixed. A correct vector value and image size did not guarantee executable reset code. Check allocated sections, virtual and load ranges, entry point, static RAM high-water mark and actual exported length using a single input snapshot. Refuse same-file and symbolic-link export targets.

High H17 mitigated. An enumerated port with no further replies could stay connected indefinitely. For an automatic STM32 session at 0.0.4 or newer, send PING after 20 seconds of silence and recycle the connection after a further 10 seconds with no nonempty line. A delayed PONG or intervening valid reply resets the timer. Check the physical timeout behavior with a stalled controller.

High H18 fixed. Two rapid clicks could satisfy confirmation unintentionally. Require the same row and key between 500 ms and 8 seconds. Clear the pending choice on page change, EEPROM use or an update. Disable reset during EEPROM operations.

High H19 fixed. u8::from_str_radix accepts a plus sign. Repeating +0 could make malformed data look like blank memory, triggering automatic initialization. Require exactly 64 ASCII hex digits and reuse a fixed page buffer for backup, verification, lease renewal and pressure history.

Medium M10 fixed. A valid but wrong DFU variant could be packaged if the manifest was regenerated, and the BIN was reopened after validating the HEX input. Check both markers and vectors and copy the same checked bytes into both outputs. Run tools/bootloader.py with --rebuild and --require-match under the documented toolchain to check provenance.

High H20 fixed. Add a stale BIN to a valid staging directory. The previous publish step verified only the listed entries and then added all matching files. Require exactly the two package pairs and three firmware files for the tag, no extra entries, and exact per-job hashes. Publish only names from the resulting verified manifest.

Low L2 fixed. The default Cargo runner under firmware/stm32f103 programs hardware. Use bash scripts/check.sh for local verification and --firmware-only when desktop dependencies are unavailable. README documents manual updates, recovery boundaries and DTR.

High H21 fixed. Zero the first page of a 4 KiB dump with alarm data at 0x0400. It used to convert to a valid empty MB03 image. Reject headerless modern records, mixed layouts and nonblank unknown data with no valid legacy records. Medium M11 fixed. Repeating an MB02 conversion without a layout change used to discard damaged or stale pressure pages. Preserve the original bytes.

High H22 fixed. A correct digest and release URL were insufficient when a package was renamed or its internal version differed. Derive the expected package version and revision from the tag and filename and compare it with the package header before any installation.

Medium M12 fixed. A gzip integrity check on .MTREE accepted a missing executable entry. Compare its complete SHA-256 listing against all packaged files and verify package versions against filenames. Low L3 addressed. Exercise launcher behavior and duplicate instance notifications in a temporary profile as part of the native package build.

High H23 fixed. A BIN round trip alone did not detect displacement of the entire HEX. Validate the Flash base and section addresses independently. Also refuse output paths that alias the input ELF or are symlinks or non-regular files.

Medium M13 addressed. The desktop and SWD script express the same 128 KiB allowlist in different byte orders. Test that mapping along with the linker addresses, udev rules and bootloader descriptors. A valid-looking DFU product string with a changed PID now fails the packaging test.
