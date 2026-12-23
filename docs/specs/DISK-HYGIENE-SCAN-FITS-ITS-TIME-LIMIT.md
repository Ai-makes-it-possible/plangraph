# DISK-HYGIENE-SCAN-FITS-ITS-TIME-LIMIT

- plan_source. keeper item plangraph:DISK-HYGIENE-SCAN-FITS-ITS-TIME-LIMIT (order of pipeline-plan-1158). Source digest SHA-256 4ae6394576c1b76e6dd9ecc9751c92133a9015c04771a0c590071622405693c2 (of the item's block in the writer brief).
- base commit. 783d0716bd82eb34d8169a8c00943527220638e7
- card SHA-256. 63336ae80b1892cbec43590716ad48ca0d3d660088f9458966ccd07babf9bac8
- tree SHA-256. 4243d072d01950394477ac5273e6993e985838c23081d393b98d7e9a4847454a
- evidence_after_deploy. 24 hours of the timer on the two affected computers with no `timed out`, each report naming measured bytes and the unit green.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The disk hygiene finishes within its time limit on every computer, spends the time on the largest things first and remembers what it measured.

## Decision sources

What exists at the base (read from the code, not reproduced; paths below `rust/worker-core/src/`):

- One pass clock with 45 s ranking, 60 s first removal, 300 s pass: `disk_hygiene_plan.rs::Budget::new`.
- A protection check that returns an error ends the pass: `disk_hygiene_plan.rs::reclaim_with_final_protection` sets `summary.error`, sets `usable = false` and keeps every candidate as `probe_unavailable`.
- A deadline is such an error: `sweep_runs.rs::target_run_ownership` returns `TimedOut` (text `timed out`) while it reads every run record, once per private target candidate. This matches the live symptom: `timed out`, nothing freed, hundreds of `probe_unavailable`.
- Every ignored `__pycache__` and `.pytest_cache` folder of a worktree is its own candidate: `disk_fast_worktrees.rs::ignored_caches`, called from `disk_hygiene_plan_discovery.rs::Layout::discover_with_build_mounts`.
- Sizes live only in memory (`disk_hygiene_plan.rs::Ranked`), so each run walks everything again.
- Ended clones come last: `bin/pg_disk_hygiene/linux_pass.rs::execute_with` calls `work_copies/reap.rs::reap_disposable` after all other stages and only if time is left. The registry row already holds `size_bytes` (`work_copies.rs::WorkCopy`).

What is new: a deadline is a partial result; large known things go first; a run folder is one entry; sizes and a cursor are kept on disk.

Decisions:

1. An error of kind `TimedOut` from any probe or discovery step keeps that path with reason `run_budget` (discovery: `discovery_budget`) and does not set `usable = false` or `summary.error`. Every other error behaves as today. Removal safety is unchanged: an item whose final check did not finish is not removed.
2. The report gets `partial` (bool) and `not_reached` (paths with reasons, largest known first, at most 50, plus the total count). A partial pass exits 0 unless a real error occurred.
3. A partial pass that freed nothing below the cleanup floor queues its alert as today but does not set the zero-progress error. A complete pass with zero progress still fails as today.
4. Run records are read once per pass into an index used for ranking. The check at the removal boundary still reads fresh.
5. Order: ended clones from the registry (by `size_bytes`, largest first), then finished run worktrees, then build targets by known size, then the rest. Unknown sizes are measured after the known large ones. Protection, lease and process checks of each stage stay as they are.
6. A run folder (below the state `runs` folder, or a registry copy with a `run_id`) yields no `__pycache__` or `.pytest_cache` candidate, and the cache sweep of `disk_hygiene.rs::sweep_checked_in` skips it. Its tree is judged and removed as one entry by the finished-run or clone stage.
7. `disk-hygiene-scan.json` in the state folder stores per candidate: device, inode, root modification time, bytes, `complete`, measured time; and the cursor (last path measured). An entry is measured again when the root identity or time changed or it is older than 24 hours. Cached sizes order the work only: removal still needs the full proof of `disk_hygiene_plan_discovery.rs::FinalProof`.
8. Measurement starts after the cursor in path order and wraps, so a second run continues. An unreadable or malformed state file is replaced, never an error.
9. The time limits, the free-space thresholds and `held_until` stay. Nothing of codex/batch-disk-limits-1141 or HYGIENE-COUNTS-HAND-WRITER-CLONES is changed.

## State and ownership

The scan state belongs to the hygiene binary. It is written atomically at the end of a pass, also a partial one, and only with `--apply` or `--state` given by a test; a dry run reads it and writes nothing. Entries whose path is gone are dropped. Concurrent passes are last-writer-wins: the file only orders work.

## Call paths

- E1. `bin/pg-disk-hygiene.rs::run` -> `execute` -> `linux_pass.rs::execute_with`, started by `pg-disk-hygiene.timer` and the pressure sampler. The Windows pass (`windows.rs`) is not changed.

## Reuse

Extend `Budget`, `rank_candidates`, `HygieneReport`, `Registry::local_copies` and the existing atomic private write (`run/record_io.rs::atomic_write_private_checked`). No second walker, no second candidate list, no new timer.

## Tests

All in `bin/pg_disk_hygiene/scan_budget_tests.rs`, through `execute_with` with an injected `Budget.clock`; each fails on the base. Slice S1, partial result: X1 to X3. Slice S2, order and run folders: X4 to X6. Slice S3, memory between runs: X7 to X9. The slices share `disk_hygiene_plan.rs` and `linux_pass.rs`, so they run in this order. No other item of this batch touches these files.

- X1. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_deadline_in_a_protection_probe_is_partial_not_failed. Asserts B1's report: no error, `partial` true, `not_reached` names the path.
- X2. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_non_deadline_probe_error_still_fails. Asserts B1's unchanged error path.
- X3. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::zero_progress_of_a_partial_pass_queues_the_alert_without_error. Asserts B1's alert rule.
- X4. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::five_thousand_small_folders_and_two_large_targets_report_both_targets. Asserts B2's large things first.
- X5. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_run_folder_is_one_entry_without_python_cache_rows. Asserts B2's one entry per run folder.
- X6. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::ended_clones_are_handled_before_small_candidates. Asserts B2's stage order.
- X7. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_second_pass_starts_where_the_first_stopped. Asserts B3's cursor.
- X8. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::unchanged_entries_are_not_measured_again. Asserts B3's size cache.
- X9. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_bad_state_file_is_replaced. Asserts B3's recovery from a bad state file.

## Non-goals

No new thing to delete, no change of age floors, thresholds, leases, protection rules or time limits, no unit file change, no Windows change.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A pass that runs out of time ends as partial, names what it did not reach and stays green. | X1 X2 X3 |
| B2 | E1 | The time goes to the largest known things first and a run folder counts once. | X4 X5 X6 |
| B3 | E1 | A later pass continues and reuses what an earlier one measured. | X7 X8 X9 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
