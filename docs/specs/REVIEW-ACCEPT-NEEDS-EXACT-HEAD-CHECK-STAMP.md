# REVIEW-ACCEPT-NEEDS-EXACT-HEAD-CHECK-STAMP

- plan_source. Operator item A review ACCEPT counts only with an exact-head check stamp; a seat that ran no tests cannot accept code that does not compile SHA-256 29922ab6e14a9da7f767b5a9191beb22907a418839204df7845b913ffb7b2204
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. b14b3bd6896f0d2c9159e1d5f5b020ed31ef83fe1ac440966e1188aec6c04320
- tree SHA-256. 920059936e83a73c81a5a444832bdc648df21dd845ff9aef911d592508122e3d
- evidence_after_deploy. Verify every train-4 batch acceptance carries a trusted check-role stamp bound to that review head. Report each acceptance with matching receipt identity and any needs-check runs, including seats that reported no tests.

## Objective

Require a passing check-role stamp for the exact reviewed commit before counting ACCEPT.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “A review ACCEPT counts only with an exact-head check stamp; a seat that ran no tests cannot accept code that does not compile”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- Bind the check-role result to the repository and complete reviewed Git SHA before dispatch. Use the validated stamp from `rust/worker-core/src/worktree.rs::fast_check_stamp` and `rust/worker-core/src/fast_check_stamp.rs::text_is_green`, including the existing full validator when required by policy. A seat's own TESTS text cannot substitute.
- `rust/pg-spawnd/src/native_batch_steps_actions.rs::stamp` checks at the batch step boundary. `rust/pg-spawnd/src/native_writer_review_record.rs::record_head_acceptance` currently checks seat identities and head but does not bind stamp evidence there. `c4ba3ea3e` is a matching off-main implementation to compare with current batch and CLI paths.

## State and ownership

- Use authoritative check-role evidence when building the seat brief, storing the verdict and joining the round. If the trusted check is missing, failed, unusable or for another head, persist needs-check together with the raw seat observation. Do not produce accepted_at, acceptance receipts or approval from it.
- Use an immutable receipt reference at acceptance. A rebase, merge or fix that changes the candidate head needs a new stamp. Resume and deferred completion verify the same exact-head result before publishing acceptance. Record a successful witness without relying on the reader's local checkout path.

## Call paths

- E1. Route native single, grouped and batch-review acceptance through `rust/pg-spawnd/src/native_writer_review_record.rs::record_head_acceptance`. `rust/plangraph-cli/src/review_outcome.rs::evaluate_seat_record`, its dispatch caller and `review_join.rs::write_approval` must apply the same condition on any direct CLI path allowed to publish the counted ACCEPT. Include the sanitized check result in the review prompt.
- Coordinate the shared native/CLI binders with REVIEW-MD-FINDINGS and REVIEW-BLOCK-RULE. Retain the existing distinction between the check-role stamp and the per-review selected-test receipt in `rust/pg-spawnd/src/review_check_receipt.rs`.

## Reuse

- Reuse the existing fast-check stamp authority, persisted review-round receipts and native batch admission/push checks. Compare against `c4ba3ea3e` rather than creating a separate stamp format.

## Tests

- X1. E1, changed. cargo target review_accept_stamp::review_accept_without_exact_passing_stamp_is_needs_check. Asserts B1's missing, failed, malformed and other-head stamps cause needs-check while the same valid review counts with a passing exact-head stamp
- X2. E1, changed. cargo target review_accept_stamp::group_and_resumed_accepts_validate_the_same_stamp. Asserts B2's group joins and resume enforce the check while a seat with TESTS none can count only with a valid check-role stamp

## Non-goals

- Keep canonical reviewer verdict parsing and family requirements. No changes to protected gate configuration or check selection.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies missing, failed, malformed and other-head stamps cause needs-check while the same valid review counts with a passing exact-head stamp. | X1 |
| B2 | E1 | The fixture verifies group joins and resume enforce the check while a seat with TESTS none can count only with a valid check-role stamp. | X2 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_accept_stamp`

Update the affected entry-point documentation in `docs/REVIEW-METHOD.md`, `docs/SPAWNER.md` as required by the committed documentation map.

Map the new Rust sources and tests to the corresponding guide with the source-keyed fragments in the write set, using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`.

## Open questions

- How should a seat accepted in text before its exact head gets checked be handled? Options are rebind the existing verified seat after a successful check or request a fresh seat. Default to rebind only when the exact review identity is intact and policy allows it. Confirm whether train-4 historical records are available or an equivalent new audited batch is required.
