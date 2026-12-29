# TEST-FOLDERS-IN-TMP-ARE-REMOVED

- plan_source. Operator-supplied item plangraph:TEST-FOLDERS-IN-TMP-ARE-REMOVED in the spec-af-2 brief (priority 9, standard review). SHA-256 6d7269e3bbc49f5a8c275fabaee6781c4fd930277cd45aaa3b08e95d833d5ad1 (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. f5431e859795c5ede042cf80f574f5d22aa593b664846fda3137de8c8547a779
- tree SHA-256. a9532106b064c2cc73bfbd1810b3be4d741b13a328eb38c68dcd2dc87ccae1fd
- evidence_after_deploy. After authorized activation on the affected test computer, record one timer pass with removed folder and byte counts and verify no eligible folder remains older than one day on the next day.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Restore test fixture permissions on unwind and reclaim only demonstrably idle test temp folders.

## Decision sources

Tests such as `rust/plangraph-cli/src/live_page/web_jail_tests.rs` seal fixture directories. `rust/worker-core/src/disk_hygiene_plan_discovery.rs::protection_indexed` and `disk_hygiene_reclaim.rs::reclaim_with_final_protection` provide candidate verification and reclaim boundaries.

## State and ownership

Use one test-only guard in shared Rust test support. Capture original permissions before changing them, declare the guard after the temporary directory, and restore on unwinding. Cover all restrictive-directory fixtures named in the tree. Cleaner discovery matches an immediate real `.tmp*` child of the configured temp root and records one row per folder. Require ownership by the cleaner UID and newest modification/change time over the tree older than 24 hours. Reject links at the root, nested mount crossings and any protected project boundary, including the project explicitly protected by the item contract. Use existing fd and cwd checks and require a complete observation before mutating. Recheck identity and protections before restoring owner access and removing. Walk without following links, restore only the minimum owner permissions needed, and report eligibility refusals and reclaimed bytes. Use descriptor-relative verified traversal so a concurrent replacement cannot redirect permission changes.

## Call paths

- E1. Rust tests → shared fixture permission guard → TempDir cleanup, including unwind.
- E2. `pg-disk-hygiene` → discovery and final protection → reclaim.

## Reuse

Reuse the cleaner's scratch roots, open-file table, pass budget and reporting. Use the full workspace job with an empty TMPDIR after affected crate checks, plus a controlled panic in a subprocess.

Add the source-to-document mapping named in each new docs-map tree row.

## Tests

- X1. E1, changed. cargo target pg-disk-hygiene::scratch_tests::a_panicking_test_does_not_leave_its_restricted_temp_tree. Asserts B1's result. Assert a helper process unwinds, and the enclosing fixture TMPDIR is empty.
- X2. E2, changed. cargo target pg-disk-hygiene::scratch_tests::cleaner_removes_only_old_owned_idle_temp_folders. Asserts B2's result. Exercise locked children, fresh metadata, held fd and cwd, another owner, symlink, and protected project root. Assert named reasons and one row per candidate.

## Non-goals

Spawner run temporary output and memory sizing are separate items.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The isolated workspace test run and the controlled panic leave no temporary folders. | X1 |
| B2 | E2 | Cleaner removes the old fixture with a blocked child and protects all negative controls. | X2 |

The card's check command passes.
