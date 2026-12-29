# DECISION-IMPORT-LEAVES-A-RETURNED-ITEM-OPEN

- plan_source. Supplied item plangraph:DECISION-IMPORT-LEAVES-A-RETURNED-ITEM-OPEN, priority 8, review tier high. SHA-256 56c8b4b36a087f5b40d8468881179e928317d6e05c9a37728a48f4bfca70e1aa of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 053a1470a8460b67a99dc864d6a03e7c799320da93cb8ce44e0edbc429f1e501
- tree SHA-256. 5c517d40752952719ff31ebfc1f358ea03e55c05f23e0b782c6bbc208b259b64
- evidence_after_deploy. After deployment, use three hours of importer receipts and readback for the two affected items to show no epoch advances from the old rows. Operation reporting may count a successful no-op, so use the lifecycle and epoch as the proof.

## Objective

Replaying a returned import for the same decision and commit leaves the item open.

## Decision sources

`tools/md_sync_dclose.py` emits router decision and abbreviated commit in the legacy note. `review_return.rs::keep` and `give_back` record the move and return with the epoch. Match the exact item key, decision token and case-normalized eight-hex commit token in the generated line, followed by a generated return for the same epoch. Treat the importer’s optional reason suffix as contextual text. A no-SHA move or a manual note lacking the generated structure does not participate. Accept only the recognized import grammar and leave ambiguous or malformed markers on the existing path.

## State and ownership

Read the current item and its note inside the same Store write transaction as the proposed move, using the outer transaction in apply_ops. Only skip for an open item with a completed matching pair. Check original router authority and lock restrictions before returning an ordinary success object with open state and current epoch. Leave the note bytes, epoch, round and lifecycle events untouched.

## Call paths

`review_return.rs::keep_named_commit` handles both standalone `Store.set_legacy_state` and the apply_ops call of `LegacyMixin._set_legacy_state`. Retain the cleanup of the temporary batch scope on all exits.

- E1. Store legacy_state, review_return and apply_ops in the existing real Store fixture.

## Reuse

Use `review_return.rs::transaction`, its existing note format and exception preservation. The replay response keeps the normal key, state and claimed_by fields. Do not apply any of the original move bookkeeping on the no-op branch. Move the existing fixture bodies into the named child module to bring review_return.rs inside the source file cap. The original method takes every genuinely new decision or commit.

## Tests

- X1. E1, changed. cargo target plangraph_cli::keeper_policy::refresh_preview::python::claim::tests::keeper_allows_spec_only_claims_and_surfaces_the_landing_sha. Asserts B1's observable result. After a return, exact replay preserves open state, epoch and note bytes in standalone and mixed batches. Another operation in the batch commits, and a different decision or commit enters review.

Run the PostgreSQL-backed branch of the existing fixture and retain its execution marker. A skipped database branch is insufficient evidence.

## Non-goals

Proposed follow-up DECISION-IMPORT-COMPACTS-RETURN-NOTES owns bounded compaction and a safe migration for old repeated pairs. The first slice stops all new growth from exact replays.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | After a return, exact replay preserves open state, epoch and note bytes in standalone and mixed batches. Another operation in the batch commits, and a different decision or commit enters review. | X1 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
