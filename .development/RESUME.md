# Resume Misty Bridge

Read PLAN.md, PROGRESS.md and FINDINGS.md. Compare with git status -sb, git log -5 --oneline, git diff, and git diff --cached. Preserve unrelated work. Use git log -1 --format=%H -- .development/RESUME.md for the exact commit containing this checkpoint.

Last verified stage **AArch64 application, packages and isolated startup**, previous commit f9ae71c. Changed packaging/build-linux.sh, packaging/check-linux.sh, tools/test_launch.py and all four state files.

Cross-compiled and linked the real AArch64 desktop in the dev profile. Local DEB and Arch payloads, metadata, executable architecture, checksums, launcher and MTREE digests matched. Ran the application under QEMU 10.0.13 before and after stripping and extraction. Disabled autostart, icon and launcher creation and duplicate normal, --show and --autostart launches passed with an isolated profile. Rejected renamed packages and an incomplete MTREE even with valid package checksums. Reviewed diff and Bash syntax. Real windows and tray unavailable because D-Bus and Xvfb could not open local sockets. Native x86_64 release linking remains in progress.

No pending code in this stage. Reconcile any newer edits before continuing. Reproduction steps and remaining risks are in FINDINGS.md. Never run cargo run for firmware or flash.sh without --check or --export. Physical tests were not performed.

Next action: Collect the native x86_64 release build. Verify the installed paths in both package trees, check embedded firmware byte for byte against the standalone export and run packaging/verify_release.py on the seven local files. Do not publish the mixed-profile test set.
