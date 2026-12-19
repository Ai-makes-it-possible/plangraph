# FIX-ROUNDS-ESCALATE-AFTER-THREE

- plan_source: Supplied Keeper digest for `plangraph:FIX-ROUNDS-ESCALATE-AFTER-THREE`; rule 3.35 and D-6386, D-6392, D-6731 and D-6746 as amended by rule 3.100(4), D-6969.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 711c52d0fa8b29b5e6fbdd4a017eeada935e76deccde5ae4244bb178d8503a69
- tree SHA-256: f50abeb1356540ec8e637ae7d925fe1f6d2dccb1882799f2adb6f00f50d0a10b
- evidence_after_deploy: For a mixed-cause canary, capture the ledger rows, stopped decision, one routed planning result and the unchanged writer identity. Produce a receipt even if all planning legs are unavailable.

## Objective

Count every writer fix turn in one batch ledger and force an evidence-backed replan after five fixes or two consecutive fixes without progress.

## Decision sources

Rule 3.100(4), D-6969, replaces rule 3.35's old three-stalled-round and eight-round limits with five total and two without progress. Keep the all-cause counting and stronger planning leg of D-6731, and the fixed writer leg of D-6746. The round's score is the number of distinct current blocking check IDs plus distinct confirmed HIGH and MED findings on the exact evaluated revision. The baseline is the first known pre-fix blocker score. A strict decrease below the best score resets the consecutive miss count. An equal or greater verified score advances it. A failed evidence probe has no zero score and cannot reset the count. A finding or check ID remains unresolved until its real producer reports a passing result or dispositions it, and reopened entries count again. Treat the two stop conditions as hard, including the obsolete slow-progress ratio and narrow-fix continuation in `round_progress.rs::stop_reason`. Stop only an unresolved batch. A fully green accepted head at the fifth fix proceeds to ordinary admission.

The Keeper digest lists S1 and S1B as delivered and S2 and S3 as open. `round_replan.rs::plan_step` already reads findings and asks the Ports for a plan, but the base comment on `PlanInput` identifies the deterministic proposal fallback. `round_progress.rs::admit` covers several causes for separate runs and the native writer still tracks `review_rounds` locally. Integrate the existing jobs and land S2/S3 before this parent closes. Their overlapping code and tests ship in the same dependency-closed checkpoint or use the serial base containing those slices. Serialise the native retry edits with `LE-LANE-REBASE-AFTER-TRAIN-BY-HAND` before assigning authors, since both use `native_batch_steps_actions.rs` and `native_writer_flow.rs`.

## State and ownership

Use the same native batch ledger key across runs and heads and reuse its private lock. Store a unique round key of batch plus original run identity and admitted fix ordinal, source head, cause, check/finding IDs and their counts, resulting head and outcome. A physical writer turn counts once. Initial implementation, waiting for capacity, repeating a probe and re-reading a verdict do not count. If several causes lead to one turn, persist one row with the triggering cause and retain the other failed evidence. Allocate the ordinal under lock before dispatch. An acknowledged retry or crash resumes the pending turn on the existing writer without reallocation. An infrastructure-only attempt that never starts releases its reservation. Resume validates the writer, epoch and worktree using the existing owner checks. Recovery can read immutable old verdict snapshots, old cause-only rows and old numbered histories. Preserve prior ordinals and retain unknown evidence as unknown. Do not reset the global cap by moving the PR or running the planner.

## Call paths

- Bind separate runs at `runs.rs` through `round_progress::admit` and record all outcomes in that ledger. Bind in-session Codex fixes at the actual native batch action and resumed native writer entry points before the model call. A submitted CI red and a rebase conflict join the same admission path as review and fast checks. A clean rebase probe or a retry of a busy check does not make a new writer turn.
- At the two-miss stop enqueue one durable job keyed by batch and stop ordinal, hold new fixes and preserve the original writer and branch. Dispatch on the strongest available eligible planning leg returned by the route table, with complete open findings and failing command/check evidence. An unavailable route leaves the stopped job pending with a named refusal. Validate proposed slices for complete file coverage and keep a change to the global test runner by itself. Any retained continuation requires an acknowledged plan, remains with the original writer and keeps the global cap. Review the changed scope under the active repository tier and family rules.
- At five unresolved fixes queue the existing return/replan flow with the failure evidence, and stop the old batch. Return claims only with the original claim receipts and epochs after the durable replan/return job takes custody. Produce one report with cause counts, score history, selected planning leg, job status and dispositions. Never close a merged PR or release a successor's claim.

## Reuse

Extend `round_progress_history.rs` and `round_progress_verdict.rs` for observations and validated review snapshots. Use `round_replan::enqueue_stall`, `plan_step`, existing Ports and `round_replan_return.rs::original_receipts`. Preserve the legacy record compatibility and route ordering, and reference constants in the batch card instead of duplicating them as instructions.

## Tests

- `fix_round_policy_counts_mixed_causes_once_on_resume` starts with a known baseline, drives separate writer admission and an in-session native fix with red CI, fast-check, review and rebase evidence, kills and resumes one pending turn, and asserts ordinals, causes, complete evidence and writer identity.
- `fix_round_policy_two_misses_routes_once_and_retains_writer` drives actual pending-job orchestration with a fake planner transport. One decrease resets the streak, subsequent equal and worse scores stop, a replay cannot duplicate planning, unavailable routing holds, and a global test-runner change gets its own slice.
- `fix_round_policy_five_unresolved_rounds_return_original_claims` drives native and separate admission beyond a sequence of improvements, then crashes after planner or return acknowledgement. Verify no sixth dispatch, the original epoch is the sole release candidate, and a five-round accepted control is not returned.
- `fix_round_policy_legacy_missing_evidence_never_records_progress` loads legacy ledger rows, refuses malformed identity and verifies that a missing check result cannot be scored as fixed.

## Non-goals

The existing route registry owns available legs. The review and landing gates own evidence admission for any continued slice.

## Acceptance

Run the named Rust target and confirm all four cases executed. Collect one ledger-to-planner deployment witness with cause counts and the original writer identity. A PR with red checks stays off the queue under D-7267 through the same-writer fix and replan procedure.
