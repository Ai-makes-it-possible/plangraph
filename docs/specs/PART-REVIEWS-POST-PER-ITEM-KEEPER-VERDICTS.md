# PART-REVIEWS-POST-PER-ITEM-KEEPER-VERDICTS

plan_source: PLAN-pipeline-2026-12-17.v1.1.md §3.3 A10, §7, §12 D-z and MAP2-plan-to-keeper.md
base commit: green main containing the repair checkpoint and G4, or its pushed G4 head per D-7251. Repository inspection pinned to 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 8724e876e672ec4f5e127fc987a7e23df8e869b2ec32cf8ac6685689d02205f9
tree SHA-256: a3a1876600efda7cfd053862949c9c602c7874b95b7d47c4c2fc6fc49939db23
evidence_after_deploy: sanitized Keeper acknowledgement baseline, closures and attribution gaps

## Objective

Post canonical split-review verdicts and findings to the existing Keeper sink once per eligible item/epoch/round/head/serving-family tuple.

## Decision sources

- Accepted plan §3.3 A10, §7 and §12 G0/D-x/D-z. MAP2 §1 carries the two missing-key and source-identity incidents. Plan reviews r1–r3 and r5–r6 require pass, negative, same-event replay and stale inputs through the real sink, then an independent reporting baseline with no closure target.
- Start on main with the phase-1 repair checkpoint and G4 joined verdict producer landed. For dispatch before G4 lands, stack on its pushed accepted head per D-7251 and keep the live posting switch disabled until the single G0 protected validator and authorization cover this Keeper route (C18/C19 in G0b). The implementation can run locally against the existing Keeper sink before G0b, but no new live counting door activates ahead of G0b. D-z puts this checkpoint off the alpha cut.
- `review.rs::make_card` writes explicit item keys and exact diff ref. The protected reviewed manifest and commit item membership, rather than a review answer or merely a caller-supplied key, must resolve each covered item. G4 produces the exact joined group, proven scope, source runs, served family, terminal verdict and findings. Keep a negative if the validated covering family requested changes. A PASS requires that family's whole item scope complete and passing. An integration anchor alone gives no item credit. `review_part_keeper.rs::publish_anchor` on main exposes only successful integration publication and has no item delivery.
- Main Keeper `store_outbox.py::_seat_binding` accepts exactly key, epoch, round, head and seat_run. It indexes admission/payload/outcome by seat_run and locks mutation in `store_review.py::_verdict`. A run-scoped reviewer principal in `store_tokens.py::_check_run` belongs to one item key. The existing `tools/seat_verdict.py::send` / `tools/seat_backfill.py::dispatch_verdict` use a configured family reviewer principal and bound verdict delivery. Reuse this auth model for the trusted dispatcher. Credential material stays with that dispatcher.

## State and ownership

The protected dispatcher persists a private outbox entry with key, captured epoch and round, full keeper evidence head, canonical verified family, source seat IDs, validated manifest/patch identities, canonical verdict and findings. Capture the epoch/round/head from the existing Keeper item and its latest verified commit+CI evidence during admission of live item work. For historical import require the equivalent stored scope and same current item tuple. Never lift an old verdict into the current epoch/round. A forged, missing or ambiguous item attribution is a typed gap. The historical planned-leg allowance in D-x/D-z covers landing-route imports. For item credit, record unproven family as a gap unless the same protected authorization explicitly grants the historic policy to this sink. The run record and the manifest are produced by G4. Protected captured item binding and outbox entry are new A10 outputs.

Use deterministic v1 delivery identity from the canonical tuple through a length-unambiguous SHA-256 digest, as the existing binding's `seat_run` for newly projected split-item deliveries. The distinct namespace marks a delivery ID. Preserve actual G4 source seat IDs separately in verified proof and the Keeper reason. The ID is never emitted as a fabricated process run and earns no smart-seat discount in `evidence_spawner.py::smart_verdict_leg`; where the existing policy requires actual-run-specific proof, report a gap pending a sink format that carries both identities. Existing real-run receipts stay authoritative. Read matching settled original bindings before enqueueing. An ambiguous legacy same-tuple binding is held for reconciliation, with zero new post.

The dispatcher uses the existing lock/atomic outbox, immutable payload and deterministic entry ID, with server `admit_seat_verdict`, `bind_seat_verdict` and `verdict` as transaction authority. Only the matching verified family reviewer principal can bind/send. Use existing scoped spawner authorization to admit the exact item tuple. Reuse a persisted binding across crashes. Lost response leads to exact receipt readback. A repeat with different verdict or findings for the same tuple is a conflict recorded for the owner, with no second effect. A valid same-source duplicate returns the first receipt. Dry run, current-scope refusal and failure before acceptance cause no item transition. Keeper owns item lease and closure transitions.

## Call paths

Route the G4-backed producer at C07 after validated history C06, including valid negatives and delayed results, to one Rust outbox for immediate delivery, resume and explicitly authorized historical replay. The dispatcher, never the reviewer subprocess, invokes `plangraph keeper-outbox part-credit URL BUNDLE_DIR` with the configured protected credential resolver. An optional `--dry-run` only validates and reports candidates. Inventory B05 validates the vote, C16/C17 are legacy delivery/backfill semantics to reuse, C18/C19 are the pre-existing authenticated Keeper bindings/store, B22 checks coverage and D20 owns any resulting ordinary item closure. Reread the protected source and use the G0b validator/authorization for live counting. Keep original Python callers untouched unless an existing A10 call site is retired by replacing it with its one Rust invocation and no other Python change. The new path never calls landing authorization, merge backfill or a privileged close.

## Reuse

Use `review_part_families.rs::dispatch/save_join_history`, `review_part_keeper.rs::publish_anchor`, the shared G4/G0 proof validator and existing Rust `keeper_outbox` queue/transport. Extend its existing locking and bounded retry for bound verdicts. The existing Keeper writes retain state, evidence, independence and tier checks. Send findings with both positive and negative verdicts. Where the Keeper event schema does not durably store positive reason text, the existing `seat_payload` binding stores its digest. The dispatcher retains the immutable payload with its receipt in the protected outbox. Acceptance joins those records and verifies findings. Do not add a second Keeper vote store.

## Tests

- `part_credit_posts_negative_and_pass_through_keeper` drives Rust outbox and the real Keeper API/disposable store. Use separate eligible items for pass and negative, plus a two-item split from one proven family. Assert one correctly scoped Keeper event per eligible tuple, persisted outcomes and recovery of exact findings from matching bound payload/receipt. A missing-key anchor supplies no credit.
- `part_credit_idempotent_after_lost_ack_and_across_source_runs` drives the same transport with duplicate and conflicting concurrent deliveries and a process restart after commit but before acknowledgement. Assert once per tuple, including multiple source runs from the same family. Include a second independently eligible family under existing tier checks.
- `part_credit_refuses_wrong_epoch_round_head_family_and_missing_scope` starts with valid current state, then rotates each binding before replay. Assert no new outcome/closure and a typed gap. Cover an existing historical settled receipt, no-current binding, unverified head and a writer-family source.

## Non-goals

The count of closed items, landing approval, recovery of unbound historic identities by guesswork and retroactively changing a Keeper verdict are outside this item's contract.

## Acceptance

Run the named Keeper tests through auth and the transactional store. Replay from a bundle directory supplied by the attended keeper operator containing G4 manifests, retained seat records, original bindings and current evidence projections. Record a baseline of eligible tuples, acknowledged outcomes, closures, rejects and attribution gaps by reason. M1's 360 completions, 341 missing-key skips, zero local acknowledgements and 72 independent Keeper pass events are historical context only. D-l/R1 and D-z keep this off the alpha cut. Gate-affecting implementation paths carry `Gate-Edit: D-7247`; Python edits, if any, carry `Python-Edit: D-7250`.

## Write set

The card and tree name the complete implementation write set, including mapped documentation and tests. The card's check command is the local mechanical acceptance.

Ship with: none (independent Keeper credit checkpoint, with distinct approval and replay predecessors)
