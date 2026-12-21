# P1C-RECEIPT

- plan_source. Supplied keeper contract for `plangraph:P1C-RECEIPT`, pipeline-plan-1100 order of 2026-12-21 at 12.33 UTC.
- base commit. `00bd13543ca9aec5582899148e1b9d3462cb3acd`.
- card SHA-256. `8cb4e9632b64e416399e5229512673d480eaa24b72d2dab2c700505f4ff0926e`.
- tree SHA-256. `70bccbb8d41b3c165933e9e41f1b1957dece684cd4b59f270d6265d82ce6e398`.
- evidence_after_deploy. Retain representative per-harness receipts from the deployed release with sanitized witness reasons and a wrong-family refusal.

## Objective

Persist one serving receipt for each harness attempt on every role and fence review acceptance by served family.

## Decision sources

D-3676, D-3828, D-4025, D-4096, D-6329, D-6946 and D-6947 control the design. Wait for the eligibility and route-failover dependencies and the ordered alpha landing through COMBINED-RANGE-REVIEW-GATE-ON-ALPHA. `rust/pg-spawnd/src/gateway_witness.rs::prepare` supplies the existing gateway binding. Requested family and served family are distinct inputs.

## State and ownership

Persist one receipt on the owner run record for each actual harness attempt. Bind identity to run, attempt, role and harness. A configured witness that cannot be contacted is unreachable. An absent capability or missing witness is missing. An admitted observed witness derives serving identity from the source. Preserve completed earlier attempts through fallback, restart and retry. Emit a reason code without raw provider or transport data. A missing or unreachable witness cannot satisfy a fence that requires independently served identity.

## Call paths

Start with `rust/pg-spawnd/src/runs.rs::finish_with_allowlist` and `rust/pg-spawnd/src/review_retry.rs::witness`, then cover `rust/pg-spawnd/src/native_writer.rs::finish` and CLI review terminal paths that can bypass ordinary finalization. Feed the receipt for the same attempt to `rust/pg-spawnd/src/review_part_executor.rs::run` and `rust/worker-core/src/review_part_acceptance.rs::evaluate_review_join`. Verify the complete harness and role matrix after the prerequisites settle.

## Reuse

Normalize existing native CLI and gateway results in their owning crate. Reuse the existing attempt record and gateway correlation before the projection. Use `rust/worker-core/src/review_part_acceptance.rs::required_review_leg` to test admitted review seats. Preserve compatible serving fields while callers move to the receipt.

Resolve each named docs-map placeholder to its exact fragment path when binding the implementation card. Use the trimmed source pattern as specified by `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path` and update the card and tree together.

- `docs-map.d/<fragment-for-harness-receipt>.map` maps `rust/pg-spawnd/src/harness_receipt.rs` to `docs/REVIEW-METHOD.md`.
- `docs-map.d/<fragment-for-harness-receipt-tests>.map` maps `rust/pg-spawnd/src/harness_receipt_tests.rs` to `docs/REVIEW-METHOD.md`.

## Tests

The base stores provider-specific serving fields, with unsuccessful gateway states collapsed to unwitnessed. The new checks require a common three-state attempt receipt and the served-family fence.

- E1 · `receipt_distinguishes_missing_unreachable_and_harness_reported` · `rust/pg-spawnd/src/harness_receipt_tests.rs` · new. Drive attempt finalization with no witness mechanism or record, a failing configured witness transport, and an actual harness witness. Cover writer, review and research fixtures, and keep wire-compatible serving fields.
- B1 · `receipt_rejects_wrong_served_family` · `rust/pg-spawnd/src/harness_receipt_tests.rs` · new. Pass a positive verdict with a mismatch between requested and served families, then exercise a genuinely eligible served family and an unwitnessed control through the review decision.
- X1 · `receipt_stays_bound_to_its_attempt` · `rust/pg-spawnd/src/harness_receipt_tests.rs` · new. Finalize two attempts with reused run identity, a stale witness and different outcomes. Replay terminal finalization and assert one immutable receipt per attempt.

## Non-goals

Keep the P1C-PUBLISH-GATE and the metadata database in their own items. Keep raw provider responses and transport credentials out of the receipt.

## Acceptance

The card command must execute E1, B1 and X1. Capture all three witness states and the blocked acceptance on served-family mismatch. A retry after an unreachable first attempt retains its own independent result.

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd receipt`.

## Questions

The listed defaults are proposals for the owner to confirm before dispatch.

- Q1. Where does the reviewed compatibility contract place the receipt? Default. Use an additive object on the existing attempt record and keep the serving-field projection. Option. Use a versioned attempt receipt consumed by an explicitly coordinated reader cutover.

- Q2. Can an authenticated gateway response produce the same observed state as harness telemetry? Default. Keep one observed state with explicit source kind and preserve gateway trust policy. Option. Keep gateway evidence in its existing adapter until policy assigns its state.
