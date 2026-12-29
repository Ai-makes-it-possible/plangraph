# TEST-FOLDERS-IN-TMP-ARE-REMOVED

- plan_source. Operator-supplied item plangraph:TEST-FOLDERS-IN-TMP-ARE-REMOVED in the spec-af-2 brief (priority 9, standard review). SHA-256 6d7269e3bbc49f5a8c275fabaee6781c4fd930277cd45aaa3b08e95d833d5ad1 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. d14964285635bdd9bdbe24923f71dc11476ac42ed6ecf5f78813142a2ef08312
- tree SHA-256. b20a9e0d6550d42aa016dd81882538716e93d5cb60165f50d59164e58105805c
- evidence_after_deploy. After authorized activation on the affected test computer, record one timer pass with removed folder and byte counts and verify no eligible folder remains older than one day on the next day.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Restore test fixture permissions on unwind and reclaim only demonstrably idle test temp folders.

## Decision sources

Tests such as `rust/plangraph-cli/src/live_page/web_jail_tests.rs` seal fixture directories. `rust/worker-core/src/disk_hygiene_plan_discovery.rs::protection_indexed` and `disk_hygiene_reclaim.rs::reclaim_with_final_protection` provide candidate verification and reclaim boundaries.

## State and ownership

Use one test-only guard in shared Rust test support. Take and restore `Permissions` values, using a caller-supplied restricted value or closure. Keep the existing allowlisted literals at the fixture sites. Capture original permissions before narrowing them, declare the guard after the TempDir, and restore on drop including unwind. For fixtures that change working directory, hold or capture an absolute path before entering it. Cover every fixture named in the tree.

Extend `disk_hygiene_plan_site_roots::legacy_scratch` and its `scratch_age`/layout dispatch. For Linux immediate real `.tmp*` children of the configured temp root use a 24-hour floor without requiring a producer marker. Keep the marker rules on other patterns and roots. Record one candidate and one reason per folder. Never follow a link, cross a mount or enter any protected project or repository. Check cleaner ownership, inode/device, mtime and ctime, bounded process fd/cwd inventory, mounts and exclusions before permission changes at a candidate or child. Refuse under incomplete process or mount evidence. A dry run never chmods, and reports incomplete proof if permission prevents a complete walk.

In apply, for this candidate class only, the final `ArtifactWalk::step` may add only owner read/search to a verified inaccessible directory so it can enumerate descendants. Reuse the owner-access repair now used in `cargo_pool_trim::grant_write` and the held-descriptor operations in `hand_writer_output`. Verify the fd is the observed no-follow device/inode before chmod, save original permissions and original age evidence, and record the exact self-induced stamp change for final identity checking. Continue checking both timestamps of newly visible descendants against the original cutoff. Never accept a concurrent change as one of the cleaner's changes. On a refusal, incomplete proof, or time-budget exit, restore the original modes by held descriptor in reverse walk order on surviving directories. Keep restore errors visible. Publish eligibility only after the complete walk and fresh protection and identity checks. In reclaim use the same descriptor-relative operations and add owner write only for the verified unlinks, with the same restoration obligation for surviving nodes on partial failure. Use the existing lease and pass budget throughout.

## Call paths

- E1. Rust tests → shared fixture permission guard → TempDir cleanup, including unwind.
- E2. `pg-disk-hygiene` → discovery and final protection → reclaim.

## Reuse

Reuse the cleaner's scratch roots, open-file table, pass budget and reporting. The scoped permission exception belongs in the existing final proof and deletion path. Use the full workspace job with an empty TMPDIR after affected crate checks, plus a controlled panic in a subprocess.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target pg-disk-hygiene::scratch_tests::a_panicking_test_does_not_leave_its_restricted_temp_tree. Asserts B1's result. Assert a helper process unwinds, and the enclosing fixture TMPDIR is empty.
- X2. E2, changed. cargo target pg-disk-hygiene::scratch_tests::cleaner_removes_only_old_owned_idle_temp_folders. Asserts B2's result. Exercise locked children, fresh metadata, held fd and cwd, another owner, symlink, and protected project root. Assert named reasons and one row per candidate. Run the inaccessible-directory control as a non-root user, and use an injected clock to measure ctime age. Force a late refusal after temporarily opening a sealed ancestor, then verify original modes and zero deletions. Check that a dry run leaves modes intact.

## Non-goals

Spawner run temporary output and memory sizing are separate items.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The isolated workspace test run and the controlled panic leave no temporary folders. | X1 |
| B2 | E2 | Cleaner removes the old fixture with a blocked child and protects all negative controls. | X2 |

The card's check command passes.
