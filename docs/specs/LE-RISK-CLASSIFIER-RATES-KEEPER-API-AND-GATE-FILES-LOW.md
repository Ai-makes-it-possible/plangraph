# LE-RISK-CLASSIFIER-RATES-KEEPER-API-AND-GATE-FILES-LOW

Audit sampled non-strict review classes and escalate repeatable misses

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 04bb93b684e0f342fd3a1c647624729913170afd4a5c9f539f8a4322019c163d.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 75c3139c5608ae90e5ed965ca1d8e334717c53b8c249958e144899859bf4cf51
- tree SHA-256. 96a46f330453c39a3b38bb830f4df1a40134076e49bcfb7cfdc5498f44ec0442
- spec format. typed-facts
- evidence_after_deploy. Publish sampled and eligible counts, completed/lapsed/quota-exhausted outcomes, independent family pairs for V7 and the exact strict-class readback.

## Objective

Use independent, blind audit receipts to promote failed review classes to strict coverage while ordinary pending audits permit landing.

## Decision sources

D-6848 and the supplied T2 audit contract set 10%, at least 30 clean audits plus the trial thresholds for 5%, and D-aa text-only treatment until I-05. D-7358 cancels the repair activation dependency. `docs/specs/TRAIN-SELECTION-MODEL.md` describes the simulated train states. The proposed PR mapping requires the question below and uses the current independent PR policy in `AGENTS.md`. Initial tier remains protected-base policy. The audit result may escalate a class through the designated policy owner. Candidate-supplied class claims and unverified seat summaries cannot change tiers.

## State and ownership

Key records by repo, candidate, part identity and policy class. Commit the seed, sample decision, preassigned blind family order, expected receipt, first admissible deadline, cumulative active and quota-deferred time and replacement count before dispatch. Persist atomically before a restart can repeat selection. Reuse original draw and seat identity on retries. Exclude every writer family and every family counted on the original scope. If the part already has two counted families, exclude both. Preassign against the admitted families before first review. Validate against the final counted family set before crediting the audit. An overlap caused by fallback requires a recorded bounded replacement. Keep an assignment with no receipt pending before its deadline. A confirmed HIGH, a missing receipt when the applicable deadline expires, or exhausted 48 active hours or 24 cumulative deferred hours triggers the terminal disposition under the supplied contract. Read the existing boundary in `rust/pg-train-model/src/audit.rs::expire_audits` and pin exact-boundary behavior in X2. Cap replacement seats at two. Preserve an immutable paired receipt export with provenance for V7 and verify strict coverage again after escalation. Plan sequencing with LE-UNREVIEWED-WORK-REACHES-THE-TRAIN before changing their shared dispatch or gate. The audit checks its added rules on top of the counted-seat rule. Generate a separate canonical docs-map fragment for each of `rust/pg-spawnd/src/review_audit.rs`, `rust/pg-spawnd/src/review_audit_tests.rs` and the shared `rust/worker-core/src/review_audit_state.rs`. Map all three to `docs/operations/spawner-risk-assessment.md`, which is written by this card. The docs-map glob confines the generated files. Use the shared Rust type for atomic, versioned receipts from the spawner and read-only consumption by queue admission. The spawner owns the state transitions.

## Call paths

- E1. At first review of a part, sample and assign in `rust/pg-spawnd/src/review_part_families.rs::dispatch` before the original verdict is visible.
- E2. Consume the verified receipt or deadline once. Persist the exact candidate disposition and make it visible to the queue owner and protected policy owner.
- E3. Extend the crate-visible candidate verifier introduced by the counted-review prerequisite. The selected main admission caller consumes its typed audit result after the counted-review prerequisite lands. A pending audit permits admission. A known actionable result needs disposition before admission. Between admission and merge, use the attended queue owner's hold or withdrawal procedure. After merge, route a repair. Persist the corresponding receipt and recheck strict coverage. Keep the historical alpha-to-beta review gate as a read-only reference.

## Reuse

Use `rust/worker-core/src/review_part_acceptance.rs::validate_review_join_with_families` for existing counted-seat proof and the quota decision recorded by review dispatch. Exclude original counted families using the validated per-part result from LE-UNREVIEWED-WORK-REACHES-THE-TRAIN. `rust/pg-train-model/src/audit.rs` supplies simulation behavior for comparison. Its private model API is not the production service.

## Tests

- X1. E1, changed. cargo target pg-spawnd::review_audit_tests::audit_draw_survives_restart_without_duplicate_seats. Asserts B1's result. File `rust/pg-spawnd/src/review_audit_tests.rs` (new). Test new. Seed the draw and prove deterministic 10%, no second dispatch and blind eligible families.
- X2. E2, changed. cargo target pg-spawnd::review_audit_tests::audit_deadlines_reseats_and_sampling_transition. Asserts B2's result. File `rust/pg-spawnd/src/review_audit_tests.rs` (new). Test new. Exercise before expiry and at the first expired tick without a receipt, confirmed HIGH, the 48 active hour and 24 cumulative deferred hour limits, and refusal of a third replacement. Sampling changes only after both trial prerequisites pass. Quota replay preserves accumulated time.
- X3. E3, changed. cargo target fast_checks_foreign_repo::merge_candidate::audit_disposition_checks_queue_and_postmerge_actions. Asserts B3's result. File `rust/plangraph-cli/tests/fast_checks/merge_candidate.rs` (changed). Test new. After caller selection, drive the authoritative main admission preflight with a recording forge and persistent disposition fixture. A pending audit permits admission. A known actionable result blocks admission or follows the attended hold or post-merge repair path and rechecks strict coverage. Require exact candidate identity and one recorded disposition.

## Non-goals

Changing default classifier tiers first, exposing the original verdict to the auditor, and widening D-aa before I-05 are outside this scope.

## Acceptance

After activation, run the exact Rust selections below. Replay the same seed on restart then compare persisted selections, replacement counts and single disposition. Verify 30 clean audits plus the defined trial thresholds before selecting at 5%.

- `cargo nextest run --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd --no-tests=fail -E 'test(=review_audit_tests::audit_draw_survives_restart_without_duplicate_seats)'`
- `cargo nextest run --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd --no-tests=fail -E 'test(=review_audit_tests::audit_deadlines_reseats_and_sampling_transition)'`
- `cargo nextest run --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test fast_checks_foreign_repo --no-tests=fail -E 'test(=merge_candidate::audit_disposition_checks_queue_and_postmerge_actions)'`

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The same seeded draw and expected witness survive restart without duplicate seats. | X1 |
| B2 | E2 | Active/deferred limits and replacement ceiling yield terminal dispositions. Lower sampling starts only after trial eligibility. | X2 |
| B3 | E3 | A pending audit permits admission. An actionable disposition triggers the authorized queue or repair action and strict recheck. | X3 |

## Questions

- Which admission implementation will consume audit disposition? Use the same selected owner, signature and forge seam as LE-UNREVIEWED-WORK-REACHES-THE-TRAIN. Default is to hold activation until that decision and its Rust entry point are verified.
- Which published trial thresholds and protected source authorize automatic 5% and strict class updates? Option A (default) would retain 10% and publish escalation for the protected policy owner until the authority record is supplied. Option B would enable transitions from an approved typed policy record.

## Activation

The current card forbids every implementation edit until an approved activation revision removes the temporary denial and enables the exact checks. The write set records the candidate scope for review.

The base candidate verifier in `rust/plangraph-cli/src/fast_check_lane_gate.rs::require_candidate` performs read-only checks. Three related specs propose different enqueue contracts. `docs/specs/LE-DEPLOY-GUARD-CLOSED-UNBUILT.md:29` proposes queue-admit with an explicit base. `docs/specs/LE-PARALLEL-LANDERS-VOID-EACH-OTHERS-GO-UNDER-STRICT-PROTECTION.md:25` proposes queue-admit with parts and acceptance inputs. `docs/specs/PIPELINE-REVIEW-CHOKE-POINTS.md:57` proposes queue-reviewed with a manifest and a managed queue owner. The queue owner, command signature and forge seam are open. Before dispatch, the attended owner must record one authoritative caller and signature, reconcile the other proposals, and revise the read and write sets and integration test invocation to match the landed implementation. The current scope owns the proposed candidate-verifier work only. It authorizes no enqueue adapter changes. Wait for the counted-review prerequisite and serialize the shared candidate verifier change with LE-ACCEPTED-HEAD-DROPPED-FROM-TRAIN-ON-CHECKS-NO-WRITER-OR-SEAT-RAN.
