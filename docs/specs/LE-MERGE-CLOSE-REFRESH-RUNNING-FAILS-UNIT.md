# LE-MERGE-CLOSE-REFRESH-RUNNING-FAILS-UNIT

- plan_source. Item text for `plangraph:LE-MERGE-CLOSE-REFRESH-RUNNING-FAILS-UNIT` in writer brief fs1-1124, SHA-256 b94bf38f720caf61bfd319e67ea9c33f4635c7cf060ac2b87eb584029193a661.
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. 2872ef9d095c7f7c26872057fe8cc718f96203e5d2c454b081811769ada3af65
- tree SHA-256. 0c7b2d110b167aa00754e6937017f0757a0b1b30f18d54de06a3776e80713d76
- evidence_after_deploy. A day of pg-merge-close and pg-reconcile-merged runs without a failed run for a running refresh.

## Objective

A running refresh or a running pass skips a scheduled run with exit 0. The third skip in a row fails.

## Decision sources

D-6893 and the writer brief. `KEEPER-TIMERS-WAIT-FOR-RESTART-REFRESH.md` keeps a lost apply response a failure, so `merge-close` never skips or repeats a request that timed out. `reconcile-merged` counts a timeout as a skip.

## State and ownership

The unit state directory (`STATE_DIRECTORY`) holds `skipped-passes`; a completed pass removes it. A hand run has no counter: it never writes one, a timeout or another running pass exits 1, and a refresh still running at the end of the wait exits 0.

## Call paths

- E1. `merge-close --keeper-scope`: a refresh still running at the end of the wait is skipped; a running pass or a busy index is retried once after 30 s, then skipped. Only the exact busy answers count.
- E2. `reconcile-merged`: the same, and a pending refresh or a timeout counts as a skip.

## Reuse

`merge_close/refresh.rs` waiting, `feeder::KEEPER_TIMEOUT`, `feeder::MERGE_INDEX_RUNNING`.

## Tests

- X1. E1, changed. cargo target merge_close_busy::keeper_scope_skips_twice_then_fails_and_a_ready_pass_resets. Asserts B1's observable result.
- X2. E1, changed. cargo target merge_close_busy::keeper_scope_never_skips_or_repeats_a_pass_that_may_have_applied. Asserts B2's observable result.
- X3. E2, changed. cargo target merge_close_busy::reconcile_merged_counts_a_pending_refresh_and_a_timeout_as_skips. Asserts B3's observable result.
- X4. E2, changed. cargo target merge_close_busy::a_hand_run_keeps_its_state_path_and_fails_on_a_timeout. Asserts B4's observable result.
- X5. E1, changed. cargo target merge_close_busy::a_pass_that_ends_within_the_wait_completes_the_close. Asserts B5's observable result.

## Non-goals

The `--scheduled` mode, which has its own pending streak.

## Acceptance

The card check passes and `docs/keeper-operations.md` describes the skip.

| ID | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Two busy runs exit 0, the third fails and a completed run resets the count. | X1 |
| B2 | E1 | A timeout or a failure that only quotes a busy code exits 1 after one request. | X2 |
| B3 | E2 | A pending refresh and a timeout are counted skips. | X3 |
| B4 | E2 | A hand run writes no counter and keeps its state file. | X4 |
| B5 | E1 | A pass that ends during the wait completes the close. | X5 |
