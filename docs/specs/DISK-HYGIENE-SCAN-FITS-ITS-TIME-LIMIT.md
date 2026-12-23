# DISK-HYGIENE-SCAN-FITS-ITS-TIME-LIMIT

- plan_source. keeper item plangraph:DISK-HYGIENE-SCAN-FITS-ITS-TIME-LIMIT (order of pipeline-plan-1158). Source digest SHA-256 4ae6394576c1b76e6dd9ecc9751c92133a9015c04771a0c590071622405693c2 (of the item's block in the writer brief).
- base commit. 783d0716bd82eb34d8169a8c00943527220638e7
- card SHA-256. 7cc7ee0677755c318ea96501cf5045fa7f6fea7de1dd24bd04d64c4810864461
- tree SHA-256. 8cdef082227103fd39d3e9356fa0354524471ee7ef68dbb79e67c6e8b9bb5dd4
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

1. An error of kind `TimedOut` from any probe, discovery, inventory or scan step keeps that path with reason `run_budget` (discovery: `discovery_budget`) and sets neither `usable = false`, `summary.error` nor the process-reader fault. Every other error behaves as today, and an item whose final check did not finish is not removed. Three places lose or misread the kind today and change: the finished-run stage and the clone reaper turn every error into text (`disk_finished_runs.rs:233`, `work_copies/reap.rs:139`), so both put a `TimedOut` path into a typed list of `disk_hygiene::Report` that `linux_pass.rs` moves into `not_reached`; a timed-out process inventory is no reader fault (`linux_pass.rs:117-119`, `disk_finished_runs.rs:173`); the check of the cache sweep (`linux_pass.rs:234-244`) answers `false` for its tree instead of returning the error. What a stage never started because time ran out is in `not_reached` too.
2. The report gets `partial` (bool) and `not_reached` (paths with reasons, largest known first, at most 50, plus the total count). A partial pass exits 0 unless a real error occurred.
3. A partial pass that freed nothing below the cleanup floor queues its alert as today but does not set the zero-progress error. A complete pass with zero progress still fails as today.
4. Run records are read once per pass into an index used for ranking. The check at the removal boundary still reads fresh.
5. Order: ended clones from the registry (by `size_bytes`, largest first), then build targets by known size, then finished run worktrees, then the rest. Unknown sizes are measured after the known large ones. Protection, lease and process checks of each stage stay as they are. The clone proof now runs before the targets, so its Git calls, which wait without limit today (`work_copies/reap.rs` uses `git.rs::git`), take the pass deadline and the 30 s cap of `main_target_git.rs::git_until`; expiry is `TimedOut`. The finished-worktree proof stays after target reclamation.
6. A run folder (below the state `runs` folder, or a registry copy with a `run_id`) yields no `__pycache__` or `.pytest_cache` candidate, and the cache sweep of `disk_hygiene.rs::sweep_checked_in` skips it. Its tree is judged and removed as one entry by the finished-run or clone stage. The finished-run stage must then accept these caches: its proof (`merged_sweep.rs::verify_checkout`, called at `disk_finished_runs.rs:162` and `:194`) rejects any `git status --ignored` line today. For this stage only, an ignored entry inside a `__pycache__/` or `.pytest_cache/` directory does not block; every other ignored, untracked or changed entry still does, also a file or link that itself has such a name. The merged-worktree sweep (`merged_sweep.rs::remove`) keeps the strict proof. `git worktree remove` without `--force` removes ignored files. A run folder that fails the proof for another reason keeps its caches until it passes (accepted: the item asks for one entry per run folder).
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

All in `bin/pg_disk_hygiene/scan_budget_tests.rs`, through `execute_with` with an injected `Budget.clock`; each fails on the base. Slice S1, partial result: X1 to X3 and X12. Slice S2, order and run folders: X4 to X6, X10, X11 and X13. Slice S3, memory between runs: X7 to X9. The slices share `disk_hygiene_plan.rs` and `linux_pass.rs`, so they run in this order. No other item of this batch touches these files.

- X1. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_deadline_in_a_protection_probe_is_partial_not_failed. Asserts B1's report: no error, `partial` true, `not_reached` names the path.
- X2. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_non_deadline_probe_error_still_fails. Asserts B1's unchanged error path.
- X3. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::zero_progress_of_a_partial_pass_queues_the_alert_without_error. Asserts B1's alert rule.
- X4. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::five_thousand_small_folders_and_two_large_targets_report_both_targets. Asserts B2's large things first.
- X5. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_run_folder_is_one_entry_without_python_cache_rows. Asserts B2's one entry per run folder.
- X6. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::ended_clones_are_handled_before_small_candidates. Asserts B2's stage order.
- X7. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_second_pass_starts_where_the_first_stopped. Asserts B3's cursor.
- X8. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::unchanged_entries_are_not_measured_again. Asserts B3's size cache.
- X9. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_bad_state_file_is_replaced. Asserts B3's recovery from a bad state file.
- X10. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_finished_worktree_with_only_python_caches_is_removed_whole. Asserts B2's whole-tree removal with ignored caches present.
- X11. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::another_ignored_file_keeps_the_finished_worktree. Asserts B2's unchanged protection of other ignored data, a file named `__pycache__` included.
- X12. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_timeout_in_the_finished_run_or_clone_stage_is_partial. Asserts B1's typed timeout: each path is in `not_reached` with `run_budget`, a timed-out inventory sets no reader fault.
- X13. E1, changed. cargo target pg-disk-hygiene::scan_budget_tests::a_hung_git_of_the_clone_proof_ends_at_the_deadline. Asserts B1's deadline on a moved proof, with a stub `git` that sleeps.

## Non-goals

No new thing to delete, no change of age floors, thresholds, leases, protection rules or time limits, no unit file change, no Windows change.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A pass that runs out of time ends as partial, names what it did not reach and stays green. | X1 X2 X3 X12 X13 |
| B2 | E1 | The time goes to the largest known things first and a run folder counts once. | X4 X5 X6 X10 X11 |
| B3 | E1 | A later pass continues and reuses what an earlier one measured. | X7 X8 X9 |

The card's `check_cmd` passes. Live: `evidence_after_deploy`.
