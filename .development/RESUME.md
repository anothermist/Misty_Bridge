# Resume Misty Bridge

Read PLAN.md, PROGRESS.md and FINDINGS.md. Compare with git status -sb, git log -5 --oneline, git diff, and git diff --cached. Preserve unrelated work. Use git log -1 --format=%H -- .development/RESUME.md for the exact commit containing this checkpoint.

Last verified stage **Verified release profiles for x86_64 and AArch64**, previous commit 74c799f. Changed checkpoint documentation and all four state files.

Both default fat-LTO release builds and four Linux packages passed. AArch64 was cross-compiled and its extracted executable tested under QEMU. All seven artifact checksums passed, including the reference v2 BIN, release ELF and factory HEX. Both extracted desktop binaries contain the exact exported application. The verification ran again after restoring 74c799f and restaging x86_64 from the saved executable. See PROGRESS.md for SHA-256 and test counts. No uncommitted source changes. The last implementation commit is deb9aad. The remaining work requires access to DESK, native hardware or the reference toolchain.

No pending code in this stage. Reconcile any newer edits before continuing. Reproduction steps and remaining risks are in FINDINGS.md. Never run cargo run for firmware or flash.sh without --check or --export. Physical tests were not performed.

Next action: On DESK, inspect the real working tree first and preserve existing user edits separately. Import the review branch using the instructions below. Review H10 in FINDINGS.md and identify a spare board with a verified recovery path before any manual DFU test. The other open items are M14, M15 and L4. See hardware/STM32F103.md for the bench sequence.

## Recover from the private review archive

The review branch is based on 841b36107c6797f0834675c33ff1032cc1edbb5f. On DESK check the actual worktree first. The archive does not capture local user edits outside the review branch.

```sh
# Run on (DESKTOP)
git -C "$HOME/Projects/Misty_Bridge" status -sb
git -C "$HOME/Projects/Misty_Bridge" diff --stat
git -C "$HOME/Projects/Misty_Bridge" diff --cached --stat
```

From the extracted archive, run `bash import.sh` to add the local branch without switching or merging. It refuses to move an existing branch at a different commit. For independent testing, clone the bundled history into an unused directory instead.

```sh
# Run on (DESKTOP)
git clone -b review/bridge-reliability Misty_Bridge.bundle Misty_Bridge-review
cd Misty_Bridge-review
git log -1 --format='%H %s'
git status -sb
git diff --check 841b361..HEAD
cat .development/RESUME.md .development/PLAN.md
```

Only rerun checks relevant to changed components. For full verification run `bash scripts/check.sh` from the checkout with the dependencies listed in README.md. Keep the source version numbers unchanged. Do not push, tag, publish, install or program a board automatically.


## Release 0.0.6 — 2026-12-31

Last verified integration commit a1a8e35.
Release preparation changes cover both Cargo manifests and lockfiles
and all four development checkpoint documents.
Local software checks and optimized builds passed.
Resolve the release commit with git rev-parse 'v0.0.6^{commit}'.
Next verify remote publication, CI jobs and SHA256SUMS.
Then manually verify firmware 0.0.5, RF1/RF2, IR and reconnection.
See FINDINGS.md for remaining hardware risks.
No automatic flashing. Do not recreate an existing release tag.
