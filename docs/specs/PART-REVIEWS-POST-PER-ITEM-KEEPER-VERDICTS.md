# PART-REVIEWS-POST-PER-ITEM-KEEPER-VERDICTS

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.3 A10, §7, §12 D-z and MAP2-plan-to-keeper.md
base commit: green main containing the bootstrap, G3 typed findings, G4 delivery proof and the G0b C18/C19 Rust sink contract below, or their dependency-closed pushed head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 42e24048c248742af40b82a7a1510a7c45fea59a6525add3d905a8d06a936bd3
tree SHA-256: e3387e4001994f7b8bb2dc0f3d4e43402570825dbede7d20387fd6ec09a4831e
evidence_after_deploy: sanitized Keeper acknowledgement baseline, closures and attribution gaps

## Objective

Post canonical split-review verdicts and findings to the existing Keeper sink once per eligible item/epoch/round/head/serving-family tuple.

## Decision sources

- Accepted plan §3.3 A10, §7 and §12 G0/D-x/D-z. MAP2 §1 carries the two missing-key and source-identity incidents. Plan reviews r1–r3 and r5–r6 require pass, negative, same-event replay and stale inputs through the real sink, then an independent reporting baseline with no closure target.
- Start on the stated base. G3 (LE-REVIEW-VERDICT-EXTRACT-DROPS-CODEX-RUNS) supplies typed findings and G4 (REVIEW-PARTS-JOINED-VERDICT-COUNTS-FOR-LANDING) supplies the joined roster, protected delivered-input proofs and validator. Both are required by the A10 dispatch row at `keeper-batch-rest.v1.yaml:372–378`. G0b owns the C18/C19 sink and projection prerequisites below. Keep live posting disabled until those contracts and their authorization have deployed. D-z puts A10 off the alpha cut.
- `review.rs::make_card` supplies requested keys and the exact Git range. `review_part_plan.rs:24–34` has no item-membership field and `review_part_git.rs:163–205` abandons item grouping for multiple trailers or shared paths. A10 adds a supervisor-owned item-to-part artifact from the measured Git range, as described below. A PASS requires full proven item coverage from each required family and a complete reconciled decision. A negative must be a validated scoped finding.
- The legacy Keeper binds by `seat_run` and stores that value as a contributor (`store_outbox.py:379–389`). The attribution join expects real run IDs (`review_acceptance.rs:309–329`). The dispatcher uses a scoped service principal authenticated by G0b for the protected projection. A reviewer run token is scoped to one item (`store_tokens.py::_check_run`).

## State and ownership

At split admission, the supervisor uses the existing Rust Git measurement to associate each measured changed path with commits carrying exactly one canonical Plan-Item trailer. Treat both names of a rename as one path pair and verify the resulting ownership against the G4 part paths and patch digests. A part may cover several disjoint items when each changed path has one owner. Build the sorted item-to-part map and include the owned paths per part. Missing ownership, multi-key commits or shared paths produce a typed ambiguity for the affected scope and no credit for it. Never infer ownership from prompt text, part names or the requested key list. Match requested keys against the protected map. Save a version 1 private artifact with repository, base, head, manifest digest, item keys, owned paths, part indices and patch digests. Capture each item's epoch, round and head from the Keeper item and latest verified commit+CI evidence at admission. Historical replay requires the original binding and equivalent measured map for that exact range, never a binding lifted into a new round.

Extend the protected complete-history writer at C06 with a version 1 full result artifact. The supervisor atomically writes it under review state before compact history, keyed by repository, base, head, manifest and assignment generation. It contains the protected membership artifact digest, G4 roster, per-source run ID, verified family and scope, G3 typed verdict and full findings, and G4 delivery proof with its digest. Include a digest and locator for the full artifact in history. Existing compact tails remain diagnostic (`review_part_receipt.rs:21–25`). After restart and on backfill, require the matching validated pair. Missing records, missing proofs or unverified families are typed gaps. Any historical family compatibility requires explicit authorization for this sink.

**Required G0b producer contract.** At C18/C19, the protected Rust Keeper sink accepts a single version 1 reconciliation envelope per item/epoch/round/head, bound to the approved roster and manifest. Each family row carries canonical family, verdict, findings/payload digest, deterministic delivery ID (length-delimited hash of item/epoch/round/head/family), and verified source run IDs bound to their proofs. The authorized sink checks current scope, locks the item, and atomically validates, records and applies the complete decision. Its receipt returns per-family delivery IDs and dispositions plus the real contributing run IDs and acceptance head for attribution. The delivery ID never occupies the legacy `seat_run` field. G0b owns sink schema, deployment and legacy compatibility. A10 consumes and verifies it, including attribution via `review_acceptance.rs`. Require this interface as a prerequisite before dispatch.

**Required historical producer.** The authorized Keeper evidence owner uses the G0b protected projection with existing all-project receipt authority to produce a project-scoped version 1 JSON window. `store_outbox.py:397–419` requires all-project access and the legacy response omits family. The projection joins original verdict events and bindings to verified source-run evidence. It includes source snapshot/revision, project, UTC bounds, completeness and record count, and rows with key/epoch/round/head, canonical family, real run IDs, verdict, findings digest and legacy or version 1 settlement receipt ID. Include a protected source reference per row. G0b binds the exact exported bytes by SHA-256, project and UTC bounds in its producer-owned authorization record. The scoped dispatcher validates the export against that record through G0b. A missing or ambiguous family join, absent row evidence, unverified completeness or conflicting receipt holds the entire affected window with no posts. An exact settled tuple suppresses redelivery.

The dispatcher uses the existing atomic outbox and bounded retry. Reconcile all required family outcomes at the same locked item/round/head before sending any PASS. A validated scoped negative wins regardless of arrival order. Persist all eligible family outcomes for audit and apply only the normal negative transition for that item. If no negative exists, require all expected family coverage and use the ordinary tier check to apply a positive transition. Pending assignments and gaps provide no positive effect. The sink owns the final lock, current binding check, existing event/coverage rules and item transition, closing the race shown at `store_review.py:256–269,496–504`. Replay returns the persisted result without a second effect and differing payloads for the same identity conflict. Dry run or refusal makes no item transition.

## Call paths

In `review_part_families.rs::dispatch`, enqueue after validated history C06 and before the PASS-only branch at `:165–170`. Persist reconciliation triggers for both passed and valid negative terminal results and replay them from the protected source after restart. NOREVIEW and input failures create gaps. Keep C07 anchor publication PASS-only. The dispatcher invokes `plangraph keeper-outbox part-credit URL BUNDLE_DIR` for authorized replay. It authenticates through the existing outbox transport. Dry run reports candidates only. Inventory B05/G0b validates the votes, C16/C17 supply the delivery/backfill semantics, C18/C19 are the protected sink, B22 checks coverage and D20 owns ordinary item closure.

## Reuse

Use `review_part_families.rs::dispatch/save_join_history`, the split Git measurement and G3/G4/G0b validators, and the existing Rust `keeper_outbox` queue, locking and transport. Send findings for positive and negative source rows. Keep original immutable payloads beside the protected receipt and join source run IDs against the existing acceptance reporting path.

## Tests

- `part_credit_posts_negative_and_pass_through_keeper` drives real split dispatch into the Rust outbox and the authenticated Keeper API/disposable store. Assert the post-C06 negative reaches Keeper and preserves typed findings with no anchor. In the passing control assert normal anchor publication and credit only for proven membership.
- `part_credit_measures_disjoint_and_ambiguous_item_membership` drives the supervisor using a measured two-item Git range, then multi-key and shared-path ranges. Assert exact item-to-part and path bindings in the disjoint case and typed gaps for ambiguous scopes.
- `part_credit_reconciles_negative_before_standard_tier_pass` drives both arrival orders and a concurrent replay through the same item's real sink. Verify neither order closes the item on PASS and both store the same final negative transition once.
- `part_credit_idempotent_after_lost_ack_and_across_source_runs` drives duplicate and conflicting deliveries and a restart after commit before acknowledgement. Assert one entry per family tuple and exact attribution of accepted families to actual source runs, including multiple source runs per family. Omit the full result on restart to exercise the gap path.
- `part_credit_refuses_wrong_epoch_round_head_family_and_missing_scope` starts with valid current state, then rotates each binding before replay. Assert no new outcome/closure and a typed gap. Cover an existing historical settled receipt, no-current binding, unverified head and a writer-family source.
- `part_credit_historical_projection_requires_complete_family_evidence` drives real replay with a sealed complete projection, then missing family, incomplete window and unverified seal controls. Require zero posts in each incomplete case and exact suppression of a proved settled tuple.

## Non-goals

The count of closed items, landing approval, recovery of unbound historic identities by guesswork and retroactively changing a Keeper verdict are outside this item's contract.

## Acceptance

Run the named supervisor and Keeper tests through auth and the transactional store. Replay an explicitly supplied bundle directory with protected G3/G4 results, measured membership, original bindings and the sealed G0b historical projection. Record eligible tuples, acknowledged outcomes, closures, rejects and attribution gaps by reason. D-l/R1 and D-z keep this off the alpha cut. Gate-affecting implementation paths carry `Gate-Edit: D-7247`.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (independent Keeper credit checkpoint, with distinct approval and replay predecessors)
