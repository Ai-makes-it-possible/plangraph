# REVIEW-ACCEPT-NEEDS-EXACT-HEAD-CHECK-STAMP

- plan_source. Operator item A review ACCEPT counts only with an exact-head check stamp; a seat that ran no tests cannot accept code that does not compile SHA-256 29922ab6e14a9da7f767b5a9191beb22907a418839204df7845b913ffb7b2204
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 836dae3061b4c2032129e4c28cda34fa31e2f4235e8e6cbc16a4ff3b75c3d667
- tree SHA-256. 4d1879bd459320de6fb17a28479161869490ee4fa2b1c4879b7a544b93ecd527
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

- E1. Route native single, grouped and batch-review acceptance through `rust/pg-spawnd/src/native_writer_review_record.rs::record_head_acceptance`. Include the sanitized check-role result in the brief. Route CLI seat evaluation through `rust/plangraph-cli/src/review_outcome.rs::evaluate_seat_record` and pass the same verified stamp to each publication path.
- E2. Enforce before the ordinary CLI approval write in `rust/plangraph-cli/src/review.rs:614–635`, the separate split approval in `rust/plangraph-cli/src/review_join.rs::write_approval`, and the late result in `rust/plangraph-cli/src/review_seat_completion.rs::finish`. Carry the trusted repository, head and stamp reference from dispatch into the deferred run binding. On a missing, failed or mismatched stamp, publish needs-check rather than a late PASS or an approval. Verify the saved identity on resume. Apply the same receipt validation when `rust/plangraph-cli/src/review_join.rs::approval_families` reads newly published approvals for `rust/plangraph-cli/src/review_gate.rs::check`.
- Coordinate the shared native and CLI binders with REVIEW-MD-FINDINGS and REVIEW-BLOCK-RULE. The check-role stamp and the selected-test receipt in `rust/pg-spawnd/src/review_check_receipt.rs` are separate proofs.

## Reuse

- Reuse the existing fast-check stamp authority, persisted review-round receipts and native batch admission/push checks. Compare against `c4ba3ea3e` rather than creating a separate stamp format.

## Tests

- X1. E1, changed. cargo target review_accept_stamp::review_accept_without_exact_passing_stamp_is_needs_check. Asserts B1's missing, failed, malformed and other-head stamps cause needs-check while the same valid review counts with a passing exact-head stamp. Test file `rust/pg-spawnd/tests/review_accept_stamp.rs` (new).
- X2. E1, changed. cargo target review_accept_stamp::group_and_resumed_accepts_validate_the_same_stamp. Asserts B2's group joins and resume enforce the check while a seat with TESTS none can count only with a valid check-role stamp. Test file `rust/pg-spawnd/tests/review_accept_stamp.rs` (new).
- X3. E2, changed. cargo target review_accept_stamp_cli::foreground_split_and_late_publication_require_the_stamp. Asserts B3's real split and non-split approval writers and the deferred finisher refuse an absent or wrong-repository or wrong-head stamp, then publish with the matching passing stamp. Test file `rust/plangraph-cli/tests/review_accept_stamp_cli.rs` (new).

## Non-goals

- Keep canonical reviewer verdict parsing and family requirements. No changes to protected gate configuration or check selection.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies missing, failed, malformed and other-head stamps cause needs-check while the same valid review counts with a passing exact-head stamp. | X1 |
| B2 | E1 | Group joins and resume require the passing stamp even when the seat reports TESTS none. | X2 |
| B3 | E2 | Split, non-split and deferred CLI entry points enforce the same repository and head identity. An unstamped seat remains needs-check and never emits PASS or approval. | X3 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_accept_stamp && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test review_accept_stamp_cli`

Update `docs/REVIEW-METHOD.md`, `docs/SPAWNER.md`, `docs/native-codex-writer.md` for the affected entry points and committed documentation map.

Before dispatch, expand `docs-map.d/<fragment>.map` in the implementation card and tree to one exact source-keyed row per new Rust file without a matching committed rule. Derive each path with the public `rust/worker-core/src/writer_docs_map.rs::fragment_path` export and map the source to its write-set guide.

## Open questions

- How should a seat accepted in text before its exact head gets checked be handled? Options are rebind the existing verified seat after a successful check or request a fresh seat. Default to rebind only when the exact review identity is intact and policy allows it. Confirm whether train-4 historical records are available or an equivalent new audited batch is required.
