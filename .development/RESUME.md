# Resume Misty Bridge

Read PLAN.md, PROGRESS.md and FINDINGS.md. Compare with git status -sb, git log -5 --oneline, git diff, and git diff --cached. Preserve unrelated work. Use git log -1 --format=%H -- .development/RESUME.md for the exact commit containing this checkpoint.

Last verified stage **DFU variant validation and offline rebuilds**, previous commit 1ed4a2d. Changed .github/workflows/linux-release.yml, firmware/bootloader/stm32f103/README.md, packaging/build-factory.sh, tools/bootloader.py, tools/test_firmware.py and all four state files.

Both reference images passed digest, size, vector and interface checks. Rebuilt both variants twice in separate directories with GCC 14.2.1. Each was repeatable at 6824 bytes, different from the 6384-byte project binaries built with GCC 16.2. Kept the original images. Shell syntax, diff, 18 negative cases, exported firmware, factory HEX round trip and all three firmware checksums passed. Full desktop suite before the latest EEPROM scenario passed 48 tests. Rerun with that case in progress.

No pending code in this stage. Reconcile any newer edits before continuing. Reproduction steps and remaining risks are in FINDINGS.md. Never run cargo run for firmware or flash.sh without --check or --export. Physical tests were not performed.

Next action: Run the combined host and firmware checks, collect the full desktop test result, then validate packages built from the current x86_64 release and aarch64 cross build.
