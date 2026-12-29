# TEST-FOLDERS-IN-TMP-ARE-REMOVED

- plan_source. Operator-supplied item plangraph:TEST-FOLDERS-IN-TMP-ARE-REMOVED in the spec-af-2 brief (priority 9, standard review). SHA-256 6d7269e3bbc49f5a8c275fabaee6781c4fd930277cd45aaa3b08e95d833d5ad1 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 9b1d699b82a3a260df2e22e6f5e52778283dedb28d1ac92c09576605a3c87ac7
- tree SHA-256. 494980d4e202df55ed28c502b86d589e7b5fa63c21899aee80201f55b5ee08dd
- evidence_after_deploy. Run the affected web-jail tests and forced-panic fixture in an isolated TMPDIR and verify the fixture roots are removed.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Restore sealed test fixture permissions on panic so TempDir can remove the tree.

## Decision sources

live_page/web_jail_tests.rs sets sealed fixture directories to mode 000 at lines 174, 271 and 379. pg-hook/tests/secret_watchdog.rs sets mode 000 before a branch that can skip the unreadable-file assertion.

## State and ownership

Add one Unix Rust test-only guard in rust/test_support/temp_permissions.rs. Capture original permissions before narrowing and restore them during Drop, including unwind. Declare the guard after TempDir. Use an absolute path or hold the verified file descriptor so restoration is independent of the current working directory. At the existing fixture sites preserve the intended restricted mode until the test's last relevant assertion. If production cleanup already removed the fixture, there is nothing to restore. Keep other restore failures visible without double-panicking during unwind.

## Call paths

- E1. Web-jail and hook fixtures → shared permission guard → TempDir drop.

## Reuse

Place the panic regression in the scratch_tests child temp_permissions_tests.rs. Move the existing separately mounted scratch-root case into its own child to bring scratch_tests.rs below the file budget without changing its assertions. Map both test modules and the shared helper to docs/disk-hygiene-scan.md. Review: rejected, cleaner changes belong to a separate reclamation item. disk_hygiene_rank.rs calls ArtifactWalk before reclaim and a permission error currently becomes probe_unavailable, which disk_hygiene_reclaim.rs skips. The reclamation item must defer only this refusal for verified .tmp* trees into final apply, with no chmod in rank or dry run. Limit the new ctime guard to trees requiring permission repair so the mtime-aged .tmp-spawnd release fixture still exercises its existing path. Its own check must run release_tests.rs and the new scratch case under pressure_tests::scratch_tests.

## Tests

- X1. E1, changed. cargo target pg-disk-hygiene::pressure_tests::scratch_tests::temp_permissions_tests::a_panicking_test_does_not_leave_its_restricted_temp_tree. Asserts B1's result. Run an isolated fixture subprocess which obscures a nonempty child and unwinds deliberately. Verify restored mode before TempDir drop and an empty enclosing TMPDIR after exit. Run the unreadable-mode control as a non-root account.

## Non-goals

The remaining permission fixtures, the full-workspace empty TMPDIR proof and cleaner reclamation follow separately.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The covered fixtures can narrow permissions and still release their temporary files on success or panic. | X1 |
