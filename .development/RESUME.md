# Resume Misty Bridge

Read PLAN.md, PROGRESS.md and FINDINGS.md. Compare with git status -sb, git log -5 --oneline, git diff, and git diff --cached. Preserve unrelated work. Use git log -1 --format=%H -- .development/RESUME.md for the exact commit containing this checkpoint.

Last verified stage **EEPROM session, lease and recovery**, previous commit 4982477. Changed desktop/src/alarm_link.rs, desktop/src/serial.rs, firmware/stm32f103/src/eeprom.rs, firmware/stm32f103/src/main.rs and all four state files.

18 isolated desktop tests passed including replug, DFU exclusion and interrupted backup. Firmware host tests and release passed. 97,808 bytes in Flash and 15,448 static RAM. Export, factory round trip, eight negative cases and diff checks passed. Full desktop tests in progress.

No pending code in this stage. Reconcile any newer edits before continuing. Reproduction steps and remaining risks are in FINDINGS.md. Never run cargo run for firmware or flash.sh without --check or --export. Physical tests were not performed.

Next action: Unify atomic configuration saves and guard against unreadable controller exclusions.
