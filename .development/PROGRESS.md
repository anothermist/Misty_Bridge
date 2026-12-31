# Engineering progress

## Current verification summary

The entries below this summary are chronological. Later checks supersede earlier pending results. The final verification set uses optimized release profiles on both architectures.

| Component | Result |
| --- | --- |
| Desktop | 49 passing Rust tests including pseudo-terminals, EEPROM peer simulation and Slint software rendering at 1880 × 980 |
| MCU | 14 portable Rust tests passed. Optimized thumbv7m-none-eabi application 97,824 of 122,880 Flash bytes. Static RAM 15,536 of 20,480 bytes |
| Change from 841b361 | +2,656 bytes of Flash and −1,464 bytes of static RAM. Remaining 4,944 bytes do not establish the peak stack margin |
| Offline validation | Eight EEPROM tests, three hardware mapping tests, 24 rejected firmware inputs, 48 installer scenarios and nine release scenarios passed |
| Packages | DEB and Arch payload comparisons passed for x86_64 and AArch64. Launcher and single-instance checks passed natively on x86_64 and under QEMU on AArch64 |
| Toolchains | Local Rust 1.101.0 with locked dependencies. CI pins 1.100.1. Bootloader checks retained the repository BIN files |
| Limits | No device programming, electrical measurements, native ARM execution, GUI session, live installation, GitHub Actions run or publication |

### Verified local assets

The binaries use desktop 0.0.5 and firmware 0.0.4. The x86_64 packages were restaged from the same optimized executable after a workspace restart. These hashes refer to the final local verification set. The archives are private test outputs.

```text
0f9e3fce7f16628c5c7fa924d90775d18662e76da0ca24cb9c7dced813922274  misty-bridge-bootloader-128.bin
811f7a76b7b3377aa2b413d295a05538c8aa50368274197ae98cae1605cb7d50  misty-bridge-factory-128.hex
18f0bab3222140f8243870e6a75b1e6d9080f5acdc448925f398da3f2e4745f0  misty-bridge-stm32f103.elf
0c81da1f2dcf3738a176da1a77e3006c396b0259d4422694130bf7a2dbdb505d  misty-bridge-0.0.5-2-x86_64.pkg.tar.zst
0af3bdce500652a5483d6fbc90e93eeec634e81b6180001b023d617530e932cb  misty-bridge_0.0.5-2_amd64.deb
260586101c74335e3bb7207808ced6646839933b8f5aa499292d66e691edf9b4  misty-bridge-0.0.5-2-aarch64.pkg.tar.zst
47150d607072c0c42613640927fcb9c53b07827a6d2bf8d35185f3a7fb5fb966  misty-bridge_0.0.5-2_arm64.deb
```

## Stage history

## Recovered baseline
Isolated checkout of anothermist/Misty_Bridge main 841b36107c6797f0834675c33ff1032cc1edbb5f. Git fsck, status, staged, unstaged and untracked checks passed. No existing edits to include. Clean baseline checkpoint 7639349. DESK was inaccessible. A previous ephemeral environment expired before delivery. The hashes and results in this branch refer to the reconstructed work only.

## RTC response and sensor cadence
The new weekday test reproduced the two-byte versus three-byte panic on the old frame implementation. All seven host tests now pass. Thumb release build and export passed at 95,368 B and 17,000 B static RAM. Reviewed diff. Invalid BCD and 12-hour time are covered.

## Offline firmware image validation
Bash syntax, release ELF, factory HEX round trip, both checked-in bootloader hashes and 8 rejection cases passed with an OpenOCD trap and optimized Python. Diff reviewed. Original bootloader artifacts preserved.

## Manual DFU and per-controller recovery
Ten isolated identity and updater tests passed with the real embedded application. Inspected both job constructors, controller identity checks, gate ordering and diff. Full desktop and Slint build still running. Pending firmware RF, IR and display changes are outside this commit.

## NEC capture and cooperative SPI writes
10 host tests, release build, factory round trip and 8 rejection cases passed. Application 95,824 B and static RAM 15,144 B. Verified both RF channels across counter wrap and standard and extended NEC frames. Checked diff. Actual scheduling latency and peak stack use require hardware.

## USB and UART session framing
13 firmware host tests passed. Locked release build, image checks, factory round trip and diff passed. Baseline 841b361 rebuilt separately at 95,168 B and 17,000 B static RAM. Current 97,672 B and 15,448 B. Verify actual DTR changes, ZLP behavior and stalled host recovery on the bench.

## Desktop transport recovery
14 isolated host tests passed for identity, update guards, transport framing and backoff. A new Linux pseudo-terminal integration test is pending the full Slint build. Reviewed diff. No hardware touched.

## EEPROM session, lease and recovery
18 isolated desktop tests passed including replug, DFU exclusion and interrupted backup. Firmware host tests and release passed. 97,808 bytes in Flash and 15,448 static RAM. Export, factory round trip, eight negative cases and diff checks passed. Full desktop tests in progress.

## Offline EEPROM migration
Reproduced seven failures on the previous utility. All five test methods now pass under python3 and python3 -O across seven sizes. Reviewed diff, no EEPROM hardware accessed.

## Installer checks
Bash syntax and 28 simulated installer scenarios passed across DEB and Arch for x86_64 and aarch64. Stubs intercepted downloads, package queries and sudo. No installation. Reviewed diff. Desktop storage edits still await full tests.

## Hardware map and DAPBoot source review
Verified all 16 RF inputs, press and release labels and desktop names with python3 tools/test_hardware.py. Both bootloader variants built from the bundled tarball and patches with GCC 14.2.1, Binutils 2.44 and Newlib 4.5. Each BIN is 6,824 bytes. Their hashes differ from the supplied reference set built with GCC 16.2.0. Kept the original verified release files. Diff checked. No board tests.

## Atomic storage and controller exclusions
19 isolated tests passed. The desktop and Slint test objects compiled. Initial Cargo link lacked libudev.so in the extracted SDK. Restored SDK links to system libraries and relinked these objects with cc. All 41 tests passed, including two pseudo-terminal sessions, malformed frames, concurrent writers and exclusion settings. Full Cargo rerun planned. Diff checked.

## Disconnect handling and long-running RF
14 host tests passed including HID press and release packets, the full RF pin test, locked Thumb release build, factory round trip, eight rejection cases and diff checks. 97,824 B in Flash, 15,536 B static RAM. Timing and worst-case stack still require a board.

## Package staging and release gates
Local DEB and Arch staging passed for an AArch64 ELF fixture and the x86_64 desktop test harness. Compared extracted usr trees, executables, metadata, MD5, MTREE gzip stream and SHA-256. Rejected ARM microcontroller ELF, staging into dist, staging in Actions and a mismatched tag. Parsed YAML and all ten shell blocks, ran bash -n on packaging scripts. Verified actual BIN, ELF, factory HEX and SHA256SUMS-firmware. Final application builds pending. No remote workflow or install.

## Independent action and script previews
All 47 tests passed in the combined desktop run. Five binding and script tests passed again separately. Saved values and file contents were checked across RF1 D0 and RF2 D0, opposite groups, direct actions, disabled previews and invalid script drafts. No Home Assistant actions or scripts invoked by preview tests. Reviewed diff.

## Camera error recovery and decoding
47 desktop tests passed in the combined run, including three camera tests repeated independently. Tested invalid detection metadata, marker splits, burst coalescing, incomplete tails, JPEG snapshots and the 16 MiB cap. Checked diff. No live camera.

## ELF integrity and source preservation
Reproduced acceptance of a missing .text, non-code .text, out-of-bounds .bss and a stack pointer in static RAM. The revised offline export test passed 14 negative cases, factory round trip and original manifest comparison. Firmware build, 14 host tests, all three archived release hashes, Bash syntax and diff passed. Earlier release ELFs are linked at 0x08000000 and remain unsuitable for the offset DFU slot.

## Recovery when a port stays open but stops responding
20 isolated tests passed, plus the 48-test desktop run and a subsequent replay of the linked test binary after restoring e87f88c. AArch64 cargo check passed. Diff reviewed. Manual ports and unrecognized devices never receive heartbeat traffic.

## Slint DFU interaction and rendering
48 desktop tests passed, including the actual SettingsWindow rendered with the software renderer at 1880 × 980. Replayed the linked test binary after restoring the workspace. Simulated pointer events and a controlled clock verified both rows, page changes, timeout, busy state and a double-click. The callback only records arguments. Reviewed the Peripherals screenshot and diff. No USB or DFU operations.

## EEPROM page validation and simulated controller
Added six peer scenarios using the real request registry. A signed hex reply failed the new regression test before the fix. All 21 isolated tests passed afterwards. The simulation checks a complete blank initialization, occupied memory, a changed address, a verification mismatch, a rejected final reload, malformed hex and stale session responses. Checked diff. No physical access. Rerun the full Cargo suite.

## DFU variant validation and offline rebuilds
Both reference images passed digest, size, vector and interface checks. Rebuilt both variants twice in separate directories with GCC 14.2.1. Each was repeatable at 6824 bytes, different from the 6384-byte project binaries built with GCC 16.2. Kept the original images. Shell syntax, diff, 18 negative cases, exported firmware, factory HEX round trip and all three firmware checksums passed. Full desktop suite before the latest EEPROM scenario passed 48 tests. Rerun with that case in progress.

## Strict release manifest
Tested stable and prerelease layouts and seven rejection cases. Parsed YAML and syntax-checked the ten shell blocks. Ran the publish step for both layouts with an offline gh stub, checking its arguments. No publishing. All packaging Bash syntax checks, 14 firmware host tests, 18 invalid inputs, five EEPROM tests, RF mapping, 28 installer cases, diff and Git object checks passed. The locked Thumb release export matched the firmware inputs of both desktop builds and the test build byte for byte. Native and cross linking still pending.

## Local verification and operator instructions
Both check modes passed offline. Full mode invoked from outside the repository with an absolute CARGO_TARGET_DIR passed 49 desktop tests, 14 firmware host tests, the locked Thumb build, two bootloader checks, 18 invalid input cases, factory round trip, five EEPROM tests, hardware mapping, installer stubs and release fixtures. Invalid options rejected. Reviewed docs and diff. The combined test command never executes the MCU runner.

## Interrupted EEPROM dump recognition
Seven regression cases failed on the previous converter. All eight test methods passed with normal and optimized Python across seven capacities. Verified a failed CLI migration left the input intact and created no output. Valid legacy copies still migrate. Reviewed diff. Linux launcher checks are in development separately and excluded here.

## Installer revision and tag consistency
Eight mismatches were accepted by the previous installer in offline runs. Bash syntax, diff and all 48 revised scenarios passed for both architectures and package formats. Covered historical revision 1, revision 2, stable and prerelease naming, metadata mismatches and an already newer installation. No actual downloads, package installs or elevated commands in the tests. Native launcher tests remain separate work.

## AArch64 application, packages and isolated startup
Cross-compiled and linked the real AArch64 desktop in the dev profile. Local DEB and Arch payloads, metadata, executable architecture, checksums, launcher and MTREE digests matched. Ran the application under QEMU 10.0.13 before and after stripping and extraction. Disabled autostart, icon and launcher creation and duplicate normal, --show and --autostart launches passed with an isolated profile. Rejected renamed packages and an incomplete MTREE even with valid package checksums. Reviewed diff and Bash syntax. Real windows and tray unavailable because D-Bus and Xvfb could not open local sockets. Native x86_64 release linking remains in progress.

## Absolute factory image addresses
Reproduced a false positive by shifting a valid factory image 8192 bytes and converting it back to the identical BIN. Verified the generated entry point, every section VMA and LMA, contiguous extent, all 23 rejection cases, the new factory build and the unchanged SHA256SUMS-firmware. Checked Bash syntax and diff. The earlier combined offline run passed 49 desktop tests, 14 firmware host tests, the package fixtures and the archive import on a dirty simulated checkout.

## USB identity and Flash capacity consistency
Three source-level hardware tests passed. Reconstructed the application UID from little-endian SWD guard words and checked the DFU capacity, slot, VID, PID and udev rules. Both distributed and both locally rebuilt bootloaders passed USB descriptor checks. The complete offline suite passed 49 desktop and 14 MCU host tests, eight EEPROM tests, 24 invalid firmware cases, installer and release simulations. Reviewed diff. No electrical or USB behavior is inferred from these checks.

## Severity and qualification review
Checked all 44 issue IDs and severity totals against the individual entries. 36 fixed or addressed, 4 mitigated and 4 open. H10 is the outstanding High issue. The locked software checks passed on Rust 1.101.0, including the 1880 × 980 Slint software-renderer test. Git integrity, the full diff and two imports preserving staged, unstaged and untracked test changes passed. The native release is still building.

## Native release and combined package checks
The locked offline x86_64 Linux release build with the unchanged optimized fat LTO profile passed. Checked runtime dependency resolution and native startup after stripping. DEB and Arch payloads matched. Verified all seven staging assets against per-job manifests and the aggregate SHA256SUMS with a cross-compiled dev AArch64 binary. Extracted executables contained the same 97,824 firmware bytes as the standalone ELF export. Verified desktop entries, udev rules and installer scripts. No install or publication. The AArch64 release build is now running separately.

## Offline distribution consistency check
The new packaging/check-distribution.sh passed with and without the aggregate manifest using the real x86_64 release and AArch64 dev packages. All staging inputs remained unchanged. Rejected stale SHA256SUMS, a v1 substitution with updated checksums, a displaced or modified factory payload and a wrong embedded image. Bash syntax and diff checks passed. The separate locked AArch64 release build is still running.

## Independent archive recovery
Recovered deb9aad from the private ZIP and Git bundle into an empty temporary directory. Verified the full commit list, Git object integrity and diff. Rebuilt the locked firmware offline from an empty Cargo target directory whose name contained a space. All portable tests and 24 negative cases passed. The exported bytes exactly matched the existing 97,824-byte image with SHA-256 c11b12c447161582cba73d0b14764eb8363000c5ad5ddcec00624b196ec4e10f. The recovered Git worktree stayed clean. Cross-release build still running.

## Verified release profiles for x86_64 and AArch64
Both default fat-LTO release builds and four Linux packages passed. AArch64 was cross-compiled and its extracted executable tested under QEMU. All seven artifact checksums passed, including the reference v2 BIN, release ELF and factory HEX. Both extracted desktop binaries contain the exact exported application. The verification ran again after restoring 74c799f and restaging x86_64 from the saved executable. See PROGRESS.md for SHA-256 and test counts. No uncommitted source changes. The last implementation commit is deb9aad. The remaining work requires access to DESK, native hardware or the reference toolchain.


## Release 0.0.6 — 2026-12-31

Merged engineering review at a1a8e35.
Desktop 0.0.6 and STM32 firmware 0.0.5 built successfully.
Passed 49 desktop tests, 14 MCU host tests, 8 EEPROM tests,
3 hardware source checks and 24 invalid firmware cases.
Installer and release checks passed.
Firmware export 97616 bytes. Static SRAM 15536 bytes.
Previous reviewed 0.0.4 firmware was manually updated on hardware.
Physical verification of 0.0.5 remains pending.
