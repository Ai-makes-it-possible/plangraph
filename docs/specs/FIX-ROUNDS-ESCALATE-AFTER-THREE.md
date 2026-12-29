# FIX-ROUNDS-ESCALATE-AFTER-THREE

- plan_source: Supplied Keeper digest for `plangraph:FIX-ROUNDS-ESCALATE-AFTER-THREE`; rule 3.35 and D-6386, D-6392, D-6731 and D-6746 as amended by rule 3.100(4), D-6969.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 1fa1b6bcf78535cb7e5adca26c8b8803a22b09f26fa4329fc479e9abb1ef1c8f
- tree SHA-256: be8cad954685e709f493879912e66fa48f40e4379509821879f1c49b51fff3e0
- evidence_after_deploy: For a mixed-cause canary, capture the ledger rows, stopped decision, one routed planning result and the unchanged writer identity. Produce a receipt even if all planning legs are unavailable.

## Objective

Preserve the earlier ledger and replan proposal for reference. Use the [batch writer](../../skills/batch-writer/SKILL.md#when-all-items-are-committed) for the current repair limit.

## Decision sources

Rule 3.100(4), D-6969, sets five total fix turns and two consecutive turns without progress. D-6731 supplies all-cause counting and the stronger planning leg. D-6746 keeps the writer leg. Score the union of distinct blocking check IDs and distinct confirmed HIGH/MED finding IDs in separate namespaces. The first complete pre-fix observation sets the best score. Each complete subsequent observation below the best resets the consecutive miss count. An equal or greater score advances it. Incomplete evidence keeps existing blockers pending and cannot establish a decrease. A fully green accepted fifth result proceeds to ordinary admission. Remove the old ratio and narrow-fix exception from the active Rust stop path.

S1 and S1B supply the persisted hold and return/report recovery. S2 owns the selected-planner transport at `round_replan_ports.rs::Ports::plan` and S3 owns the native Codex ledger connection. Both must land before this policy checkpoint. Their historical patches are `c902d37d5` and `e265d0fc7`. This card consumes their delivered paths and adds the new stop policy and observation contract. The card also declares `LE-LANE-REBASE-AFTER-TRAIN-BY-HAND` as a serial prerequisite for the shared `native_batch_steps_actions.rs`, `native_writer_flow.rs` and `docs/spawner-operations.md` writes. Apply the edges and re-anchor the writer brief to the resulting main before dispatch.

Review r1 muse: rejected, `src/plangraph/settings.py:34` supplies a legacy advisory field whose overrides are covered by `tests/test_review_method.py::test_documented_advisory_and_batch_boundaries`. Runtime Rust admission consumes `round_progress.rs::MAX_ROUNDS` and `STALL_ROUNDS`. Keep the frozen setting and its consumer contract. Update both active skill quotes and rewrite the parity test to validate their positive five/two values against the actual Rust constants and to reject stale ratio or exception wording in either rule. Separately assert that the legacy advisory field remains at its prior default and cannot override Rust admission.

## State and ownership

Use the same native batch ledger key across runs and heads and reuse its private lock. Store a unique round key of batch plus original run identity and admitted fix ordinal, source head, cause, check/finding IDs and their counts, resulting head and outcome. A physical writer turn counts once. Initial implementation, waiting for capacity, repeating a probe and re-reading a verdict do not count. If several causes lead to one turn, persist one row with the triggering cause and retain the other failed evidence. Allocate the ordinal under lock before dispatch. An acknowledged retry or crash resumes the pending turn on the existing writer without reallocation. An infrastructure-only attempt that never starts releases its reservation. Resume validates the writer, epoch and worktree using the existing owner checks. Recovery can read immutable old verdict snapshots, old cause-only rows and old numbered histories. Preserve prior ordinals and retain unknown evidence as unknown. Do not reset the global cap by moving the PR or running the planner.

At the `runs.rs` admission boundary use `round_observation = {head, checks, findings}`. Each check entry carries `source`, `id` and `status` (`failed`, `passed`, `unavailable`). Scope it to the evaluated full head. Stable IDs are the workflow job or named test ID for CI supplied by the fix-card producer, the actual check label reported by `native_writer_flow.rs::named_fast_check_failures` for fast checks, and one `integration` check per target ref for a rebase conflict. Keep paths and diagnostics as evidence fields. A passed result clears only its own ID. Review observations come from the current head-bound verdict. Its producer assigns `finding_id` from the item/part and the prior finding's stable source identifier. When the review text has no ID, use the part key and the normalized complete confirmed finding text, hashed with the existing SHA-256 implementation. Carry an original ID forward when the reviewer identifies the same finding despite changed wording. Duplicate IDs agree on state and count once. Conflicting IDs or wrong-head observations refuse.

`round_progress_verdict.rs::summarize` validates the identity and preserves the original text. Historic count-only check cards and old verdict files still parse. Their counts can account for a completed round and enforce the global cap. They cannot clear explicit IDs or certify a new best after the ledger switches to typed observations. Start the typed comparison only after the first complete typed baseline. Legacy histories retain their original stored scores. The separate-run contract and example belong in `docs/native-writer-progress-admission.md`.

## Call paths

- Bind separate runs at `runs.rs` through `round_progress::admit`. For in-session fixes the native review projection in `native_writer.rs` emits structured findings. `native_writer_flow.rs` emits typed fast-check and conflict observations. `native_batch_steps_actions.rs::fix` and `native_writer_commands.rs::resume` bind each observation and ledger reservation before calling the writer. External CI fix cards supply canonical failing/passing IDs through that same admission contract. A clean rebase probe or a retry of a busy check does not make a new writer turn.
- At `batch_writer_brief.rs` validate new typed briefs against the same Rust cap. Saved legacy briefs continue to render with the effective cap while resumed admission enforces it. Update the boundary, persisted-round and stop fixtures to exercise the new five/two behavior while retaining refusal tests.
- At the two-miss stop enqueue one durable job keyed by batch and stop ordinal, hold new fixes and preserve the original writer and branch. Dispatch on the strongest available eligible planning leg returned by the route table, with complete open findings and failing command/check evidence. An unavailable route leaves the stopped job pending with a named refusal. Validate proposed slices for complete file coverage and keep a change to the global test runner by itself. Any retained continuation requires an acknowledged plan, remains with the original writer and keeps the global cap. Review the changed scope under the active repository tier and family rules.
- At five unresolved fixes queue the existing return/replan flow with the failure evidence, and stop the old batch. Return claims only with the original claim receipts and epochs after the durable replan/return job takes custody. Produce one report with cause counts, score history, selected planning leg, job status and dispositions. Never close a merged PR or release a successor's claim.

## Reuse

Extend `round_progress_history.rs` and `round_progress_verdict.rs` for observations and validated review snapshots. Use `round_replan::enqueue_stall`, `plan_step`, existing Ports and `round_replan_return.rs::original_receipts`. Preserve the legacy record compatibility and route ordering, and reference constants in the batch card instead of duplicating them as instructions.

## Tests

- `fix_round_policy_counts_mixed_causes_once_on_resume` starts with a known baseline, drives separate writer admission and an in-session native fix with red CI, fast-check, review and rebase evidence, kills and resumes one pending turn, and asserts ordinals, causes, complete evidence and writer identity.
- `fix_round_policy_two_misses_routes_once_and_retains_writer` drives actual pending-job orchestration with a fake planner transport. One decrease resets the streak, subsequent equal and worse scores stop, a replay cannot duplicate planning, unavailable routing holds, and a global test-runner change gets its own slice.
- `fix_round_policy_five_unresolved_rounds_return_original_claims` drives native and separate admission beyond a sequence of improvements, then crashes after planner or return acknowledgement. Verify no sixth dispatch, the original epoch is the sole release candidate, and a five-round accepted control is not returned.
- `fix_round_policy_legacy_missing_evidence_never_records_progress` loads legacy ledger rows, refuses malformed identity and verifies that a missing check result cannot be scored as fixed.
- `fix_round_policy_docs_share_the_native_stop_rule` replaces the old cross-file quote test, asserting both active skill texts and preserving the independent frozen advisory default. Add a fixture that supplies the old advisory value while the Rust admission still caps an unresolved batch at five.

## Non-goals

The existing route registry owns available legs. The review and landing gates own evidence admission for any continued slice.

## Acceptance

Run the card's Rust command. It requires a passing line for each of the four behavior cases and the parity case. Collect one ledger-to-planner deployment witness with cause counts and the original writer identity. A PR with red checks stays off the queue under D-7267 through the same-writer fix and replan procedure.
