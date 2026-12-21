# P1C-RECEIPT

- plan_source. Supplied keeper contract, as recorded in this item's reviewed batch draft. SHA-256 11a2c24f4cd2092e0d0937c1123ae0daa59b1d8637da688e33d8cf6d963418a1
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. c101d3d2375d1015cba3971f8adc2693682b83dde2d24e910ffdef3b7baae36e
- tree SHA-256. 45daff23597d70b387521ce6d2f7142aa7b4aac05e04df694c3509723f14d596
- evidence_after_deploy. Retain representative per-harness receipts from the deployed release with sanitized witness reasons and a wrong-family refusal.

## Objective

Persist one serving receipt for each harness attempt on every role and fence review acceptance by served family.

## Decision sources

D-3676, D-3828, D-4025, D-4096, D-6329, D-6946 and D-6947 govern the receipt. Wait for the ordered alpha landing and eligibility and route-failover prerequisites. The base already records serving witnesses and copies kind and reason into attempts at `rust/pg-spawnd/src/review_retry.rs:657`. The split review already checks served family at `rust/worker-core/src/review_part_acceptance.rs:259`.

## State and ownership

Add `witness_state` to each final attempt's existing serving fields. Use `harness_reported` with the existing `cli_reported`, `native_harness` or `response-side-gateway-call-log` kind when an authenticated source reports identity. Keep those kinds as source provenance. Use null kind with `missing` for an absent source, absent report or unauthenticated identity. Use null kind with `unreachable` when a configured source cannot be contacted to establish identity. Record the existing reason field in each case. A completed, reachable query with no matching report is missing. Dry runs carry missing and cannot prove serving. Bind the result to the exact run, role, harness and attempt and clear stale projections between attempts.

## Call paths

Finalize through `rust/pg-spawnd/src/runs.rs::finish_with_allowlist`, `rust/pg-spawnd/src/native_writer.rs::finish` and the existing CLI review and retry adapters. The split review consumer in `rust/worker-core/src/review_part_acceptance.rs::evaluate_review_join` continues its existing kind, model and served-family checks. A record explicitly marked missing or unreachable is ineligible even if it still has a legacy observed kind or family. Old records lacking the new field retain the existing gate. An unknown explicit state fails closed.

## Reuse

Keep `rust/pg-spawnd/src/gateway_witness.rs::prepare` for correlation and reuse the request and attempt records. Retain existing witness_kind values and serving reason. `rust/plangraph-cli/src/review_gate_join_tests.rs:127` pins the existing witness rejection.

## Entry points

- E1. Daemon harness attempt finalization.
- E2. Split-review join through the existing family fence.
- E3. Retry finalization on the same owner run record.
- E4. Existing plangraph CLI gate over a split review receipt.

## Tests

The entry marker `changed` identifies an acceptance change in the spec renderer. The tree labels the corresponding test implementation as new. X4 preserves an existing test without editing it.

- X1. E1, changed. cargo target pg-spawnd::harness_receipt::tests::receipt_distinguishes_missing_unreachable_and_harness_reported. Asserts B1's observable result. File `rust/pg-spawnd/src/harness_receipt_tests.rs`.

- X2. E2, changed. cargo target pg_worker_core::review_split::part_acceptance::tests::receipt_witness_state_blocks_stale_observed_fields. Asserts B2's observable result. File `rust/worker-core/src/review_part_acceptance_tests.rs`.

- X3. E3, changed. cargo target pg-spawnd::harness_receipt::tests::receipt_stays_bound_to_its_attempt. Asserts B3's observable result. File `rust/pg-spawnd/src/harness_receipt_tests.rs`.

- X4. E4, preserved. cargo target plangraph_cli::review::gate::tests::joined::gate_refuses_a_joined_receipt_with_a_writer_family. Asserts B4's observable result. File `rust/plangraph-cli/src/review_gate_join_tests.rs`.

## Non-goals

Publication gating and metadata storage belong to their existing items. The earlier B1 objective of introducing a family fence is superseded by a state-contradiction regression on the existing fence.

## Acceptance

Require every named test across the three packages, including the preserved family-fence control. Show the three terminal states, preserved legacy receipt behavior and stale-witness rejection without losing earlier attempt receipts.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Finalize fixture roles with no source, a successful empty query, transport outage and each existing observed kind. Assert kind and reason are preserved and the added state differs. | X1 |
| B2 | E2 | Start from an otherwise valid witnessed join. Mark its attempt unreachable or missing while leaving the stale observed fields intact. The base would count that vote. Reject both states, accept the consistent reported control and preserve legacy family rejection. | X2 |
| B3 | E3 | Finalize two attempts under one run, then replay both. Assert independent immutable serving fields and no reuse of a previous witness. | X3 |
| B4 | E4 | The existing split-review gate still rejects a receipt whose served family is among the writer families. | X4 |

Run the card's `check_cmd` from the repository root. Every named test must report its own passing result. A missing, filtered or ignored test fails the command.
