# Resume Misty Bridge

Read PLAN.md, PROGRESS.md and FINDINGS.md. Compare with git status -sb, git log -5 --oneline, git diff, and git diff --cached. Preserve unrelated work. Use git log -1 --format=%H -- .development/RESUME.md for the exact commit containing this checkpoint.

Last verified stage **USB and UART session framing**, previous commit 1a2baa5. Changed firmware/stm32f103/src/cdc.rs, firmware/stm32f103/src/main.rs, firmware/stm32f103/src/wire.rs, firmware/stm32f103/tests/host.rs and all four state files.

13 firmware host tests passed. Locked release build, image checks, factory round trip and diff passed. Baseline 841b361 rebuilt separately at 95,168 B and 17,000 B static RAM. Current 97,672 B and 15,448 B. Verify actual DTR changes, ZLP behavior and stalled host recovery on the bench.

No pending code in this stage. Reconcile any newer edits before continuing. Reproduction steps and remaining risks are in FINDINGS.md. Never run cargo run for firmware or flash.sh without --check or --export. Physical tests were not performed.

Next action: Test desktop line recovery, outstanding UART replies, missing probes and connection reuse. Recheck the firmware after EEPROM changes.
