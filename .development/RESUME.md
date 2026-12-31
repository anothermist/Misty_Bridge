# Resume Misty Bridge

Read PLAN.md, PROGRESS.md and FINDINGS.md. Compare with git status -sb, git log -5 --oneline, git diff, and git diff --cached. Preserve unrelated work. Use git log -1 --format=%H -- .development/RESUME.md for the exact commit containing this checkpoint.

Last verified stage **Hardware map and DAPBoot source review**, previous commit 5f2a5d1. Changed hardware/STM32F103.md, tools/test_hardware.py and all four state files.

Verified all 16 RF inputs, press and release labels and desktop names with python3 tools/test_hardware.py. Both bootloader variants built from the bundled tarball and patches with GCC 14.2.1, Binutils 2.44 and Newlib 4.5. Each BIN is 6,824 bytes. Their hashes differ from the supplied reference set built with GCC 16.2.0. Kept the original verified release files. Diff checked. No board tests.

No pending code in this stage. Reconcile any newer edits before continuing. Reproduction steps and remaining risks are in FINDINGS.md. Never run cargo run for firmware or flash.sh without --check or --export. Physical tests were not performed.

Next action: Finish checking desktop storage, RF previews and UI. Verify packaging and the embedded firmware. Keep hardware qualification separate.
