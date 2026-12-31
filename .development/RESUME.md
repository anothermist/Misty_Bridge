# Resume Misty Bridge

Read PLAN.md, PROGRESS.md and FINDINGS.md. Compare with git status -sb, git log -5 --oneline, git diff, and git diff --cached. Preserve unrelated work. Use git log -1 --format=%H -- .development/RESUME.md for the exact commit containing this checkpoint.

Last verified stage **NEC capture and cooperative SPI writes**, previous commit 46a5f8e. Changed firmware/stm32f103/src/display.rs, firmware/stm32f103/src/ir.rs, firmware/stm32f103/src/nec.rs, firmware/stm32f103/src/radio_filter.rs, firmware/stm32f103/tests/host.rs and all four state files.

10 host tests, release build, factory round trip and 8 rejection cases passed. Application 95,824 B and static RAM 15,144 B. Verified both RF channels across counter wrap and standard and extended NEC frames. Checked diff. Actual scheduling latency and peak stack use require hardware.

No pending code in this stage. Reconcile any newer edits before continuing. Reproduction steps and remaining risks are in FINDINGS.md. Never run cargo run for firmware or flash.sh without --check or --export. Physical tests were not performed.

Next action: Bound CDC writes, handle DTR session changes and prevent stale queued commands. Retest host and ELF.
