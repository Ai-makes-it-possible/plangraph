# LE-REVIEW-CARD-NO-ITEM-KEY-VERDICT-SKIPPED

- plan_source. Supplied sb12-1102 digest for plangraph:LE-REVIEW-CARD-NO-ITEM-KEY-VERDICT-SKIPPED, 2026-12-21 12:33 UTC. SHA-256 of the embedded contract sections 0dfbbcd2b19f20e3e4869a3ac8dc8b8ab2d9720388304b97627200d39c8790f6.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. f432d503b973e16a1d5ce30562a62153a6182665b8741cc596a709da0119b841
- tree SHA-256. 31357632868f16712e1ba49a8811408f82e7cd3275f9cf05a6930bab5a79dd9a
- evidence_after_deploy. No deployment required by the item.

## Objective

Bind each counted seat to an item before launch and require a delivered Keeper review before counting the seat.

## Decision sources

Use D-5809, D-6006, D-6346 and D-7078 as cited by the item. The authority is a valid explicit `item_key` or legacy `item`, otherwise an unambiguous qualified `Plan-Item` trailer on the resolved head. Conflicting explicit fields, malformed keys and ambiguous inference refuse. An explicitly scoped part can carry the set authorized by the existing part publication contract. Judge refusals retain role `review`.

## State and ownership

Save the resolved key with the launch, attempt and refusal. Missing keys found on legacy delivery produce a durable run-addressed alert with an idempotent delivery event. Store its retry state separately from proof of verdict delivery. Use a positive Keeper readback matched to item, exact head, family and run or supported review identity. A marker with skipped, terminal or ambiguous contents supplies no approval.

## Call paths

- E1. Validate once in Rust before spawning a counted review, including the shared adapter route and part dispatch. Preserve explicit diagnostic and pre-Keeper native modes as distinct records outside the counted GO path. `src/plangraph/spawner/notify.py::_deliver_verdict` is the legacy delivery boundary to move to the Rust outbox path for counted rows. Keep production files within 400 lines by splitting the prepared-start and finish implementations out of `rust/pg-spawnd/src/runs.rs`, and move validation and its fixture tests together out of `rust/pg-spawnd/src/spawn.rs`. Preserve the existing public run entry points. Move the identity binding out of the oversized launch module into the listed delivery module.

- E2. Enforce the positive readback on `plangraph land-train finish`, before accepting the GO receipt at `rust/plangraph-cli/src/land/finish_close.rs::check_go`. The external Keeper command invoked there uses the grammar in `src/plangraph/keeper/store_runs.py::go_row_check`; reconcile any external gate caller in the rollout before advertising equivalent coverage.

## Reuse

Keep the item-key grammar in `src/plangraph/spawner/item_key.py` as the compatibility oracle. Reuse immutable scope and authenticated family bindings from `docs/specs/PART-REVIEWS-POST-PER-ITEM-KEEPER-VERDICTS.md`. Preserve the saved-payload identity and retry semantics in `src/plangraph/spawner/notify.py` while moving the affected verdict path to Rust.

## Tests

- X1. E1, changed. cargo target review_item_delivery::review_spawn_binds_item_before_start. Asserts B1's observable outcome. File `rust/pg-spawnd/tests/review_item_delivery.rs` (new). Cover missing and conflicting keys, head-trailer inference, legacy item, implement parity and a saved review-role judge refusal.

- X2. E2, changed. cargo target review_item_delivery::keyless_legacy_delivery_raises_one_alert. Asserts B2's observable outcome. File `rust/pg-spawnd/tests/review_item_delivery.rs` (new). Replay a saved keyless terminal review twice with a fixture Keeper sink. Require one visible run-named alert and no approval.

- X3. E2, changed. cargo target review_go_delivery::go_rejects_skipped_verdict_and_requires_keeper_readback. Asserts B2's observable outcome. File `rust/plangraph-cli/tests/review_go_delivery.rs` (new). Feed text ACCEPT with a skipped journal through the landing gate, then a matching delivered review. Assert the intended refusal and approval.

## Non-goals

Keep implement admission and existing Python compatibility coverage. Keep source and test files within the repository file budget.

## Open questions

- Q1. Which Keeper alert channel accepts an event with no valid item? A. Existing run incident or operator alert endpoint with run identity. B. A new run-scoped Keeper alert endpoint if A is unavailable. Default A. Hold implementation approval until the Keeper surface and any out-of-repository GO caller are confirmed.
- Q2. How should the old external gate callers pick up the enforced Rust readback? A. Cut over to the maintained landing entry point. B. Port the gate itself as a separate prerequisite with the operator's approved scope. Default A pending confirmation of the external callers.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A missing key refuses before child spawn and supported keys are persisted. | X1 |
| B2 | E2 | A legacy keyless delivery raises an alert and a skipped verdict cannot satisfy GO. | X2 X3 |

Run the card's exact named checks and require each target to report one passing test per invocation. Record the run output in close evidence. Update the mapped documentation and item changelog fragment, and record the covered capability when the card includes its registry. For added source coverage, `docs-map.d/<fragment>.map` denotes the canonical fragment per source pattern generated by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. Resolve the placeholder to concrete paths before issuing the implementation card. Map `rust/pg-spawnd/src/review_item_delivery.rs`, `rust/pg-spawnd/tests/review_item_delivery.rs`, `rust/plangraph-cli/tests/review_go_delivery.rs`, `rust/pg-spawnd/src/runs_prepared.rs`, `rust/pg-spawnd/src/runs_finish.rs`, `rust/pg-spawnd/src/spawn_validation.rs`, `rust/pg-spawnd/src/spawn_validation_tests.rs` to `docs/SPAWNER.md`.
