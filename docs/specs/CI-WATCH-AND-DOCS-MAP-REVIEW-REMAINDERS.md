# CI-WATCH-AND-DOCS-MAP-REVIEW-REMAINDERS

- plan_source. Operator-supplied item plangraph:CI-WATCH-AND-DOCS-MAP-REVIEW-REMAINDERS in the spec-af-2 brief (priority 9, high review). SHA-256 30fe453a7cdbfb914c55b5712523b16c634e52f36a6b6c2af4a5840adb50ca4c (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 04673ea8212f765ccb0ae876432e5be5c8448594214bb0253f2eeea76830daa2
- tree SHA-256. 10a5cf2c786487cf9e504b4950f5d166b51e5db7a3ad2f7a25ff3de1c87c5e7a
- evidence_after_deploy. For three days after deployment, compare watcher cancellation receipts against job and step timelines for main and record zero cancellations of attempts that were still progressing.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Use observed CI progress to decide whether an unfinished main attempt has stalled.

## Decision sources

`land/main_state.rs::stall_bound` still uses twice the median of recent green push durations with a 30-minute minimum, and `stalled` uses the attempt start. Commit `22a30ac6d` already repaired the other three findings. Preserve `ci_watch/queue_runs_tests.rs::queue_run_receipts_stored_under_another_letter_case_still_count` and the real attribute cases in `rust/worker-core/src/writer_docs_map_tests.rs`, including qualified impostors, comments and strings.

## State and ownership

Use the latest valid finish time among completed jobs and completed steps in this attempt, with the attempt start as the floor. Use the existing stall bound as an inactivity interval. Ignore invalid, future and pre-attempt times. An observed empty attempt ages from its start. An unreadable jobs response stays unknown through the existing observation error path. Refresh the attempt and recheck before cancellation so a completion between decision and action invalidates the stale decision.

## Call paths

- E1. `rust/plangraph-cli/src/land/main_gh.rs::GhSource::attempt` → `land/main_state.rs::stalled` → `ci_watch/main_freeze.rs` cancellation and land admission.

## Reuse

Reuse the attempt-specific jobs response and state evaluator, including their selection and rerun rules.

## Tests

- X1. E1, changed. cargo target plangraph-cli::ci_watch::main_freeze_gh_tests::a_full_main_attempt_is_cancelled_only_after_progress_stops. Asserts B1's result. Drive the watcher with a full attempt past the narrowed median bound. A recent job or step completion keeps it pending. An idle control cancels. A completion on the final read suppresses cancellation.
- X2. E1, changed. cargo target plangraph-cli::land::main_state_tests::stall_age_resets_only_on_valid_attempt_progress. Asserts B1's result. Cover missing and invalid timestamps and check the same boundary through main admission.

## Non-goals

Daily full-run scheduling belongs to MAIN-GETS-A-FULL-RUN-EVERY-DAY-AND-AFTER-NARROWED-MERGES.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One inactivity rule keeps the progressing attempt and cancels the stalled control. | X1 X2 |

The card's check command passes.
