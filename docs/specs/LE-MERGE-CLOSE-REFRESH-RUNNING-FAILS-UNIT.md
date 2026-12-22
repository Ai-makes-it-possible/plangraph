# LE-MERGE-CLOSE-REFRESH-RUNNING-FAILS-UNIT

plan_source: keeper digest for plangraph:LE-MERGE-CLOSE-REFRESH-RUNNING-FAILS-UNIT, writer brief fs1-1124
base commit: f8321a75122029dd7e6daf3793fbce4662d71e07
card SHA-256: 16999986e49944fa42fc9f47039d68cc95d70256b9d718ace25d1b82fd8389b4
tree SHA-256: b1904b7142e7a94ec5548ad6e37d26c0780e59c596a4895837b9eeca3560dbc5
evidence_after_deploy: A day of pg-merge-close and pg-reconcile-merged runs without a failed run for a busy keeper.

## Objective

A running refresh or a busy keeper skips a scheduled pass with exit 0. The third skip in a row fails.

## Decision sources

D-6893 and the writer brief. `rust/plangraph-cli/src/merge_close/daemon.rs::run` and `merge_close.rs::reconcile` exit 1 today.

## State and ownership

The unit state directory holds `skipped-passes`; a completed pass removes it. Without a state directory (a hand run) the old failure stays.

## Call paths

E1 `merge-close --keeper-scope`: running refresh retried once after 30 s, then skipped; a request timeout is skipped at once. E2 `reconcile-merged`: the same, and a pending refresh counts as a skip.

## Reuse

`merge_close/refresh.rs` waiting, `feeder::KEEPER_TIMEOUT`.

## Tests

`tests/merge_close_busy.rs::keeper_scope_skips_twice_then_fails_and_a_ready_pass_resets`, `reconcile_merged_counts_a_pending_refresh_and_a_timeout_as_skips`, `a_refresh_that_ends_within_the_wait_completes_the_close`.

## Non-goals

The `--scheduled` mode, which has its own pending streak.

## Acceptance

The card check passes and `docs/keeper-operations.md` describes the skip.
