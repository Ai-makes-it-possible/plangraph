# LE-MERGE-CLOSE-DONE-WITHOUT-DELIVERED-CODE

- plan_source. Supplied item plangraph:LE-MERGE-CLOSE-DONE-WITHOUT-DELIVERED-CODE, priority 8, review tier high. SHA-256 5d52b0cc169a83308310603146630bc0b126b5ad304e2f2d5818def14258d0c5 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 77a5859785f5655fca533700d0fa94d33f4f78b0014c6825bf1e350eb9cd34c7
- tree SHA-256. fe62eaaa14ed5c78da6fd026ecaaaea249d166a17784df2791be6069c4ff404f
- evidence_after_deploy. Keep the native close report, item state and refusal for both fixture landings. Normal Keeper rollout provides production evidence.

## Objective

A copied Plan-Item trailer on an unrelated fix cannot prove delivery for a scoped item.

## Decision sources

PR #1713 lands specifications. Changes 31f2c1c9f and e51a16efb attribute contribution and verify it survives the merge, but `claim_landings.rs::Observation::delivery_names` still qualifies any non-spec path. Use the reviewed item's write scope from the spec card at the contributing commit's protected base, independent of files introduced by the alleged delivery. Qualify exact paths and declared directory scopes with component boundaries.

## State and ownership

For a scoped item, credit only a commit bearing the exact item trailer whose qualifying paths overlap the trusted scope and remain in the final landed tree. Exclude bookkeeping fragments in changelog.d, capabilities.d and docs-map.d from delivery evidence, while allowing scoped docs or tests when those are the item’s actual output. A malformed or unreadable expected scope is unknown and leaves the item open. Legacy items without a pinned spec retain their current delivery policy. Bind cached path scope to immutable revision and item identity.

## Call paths

`delivery.rs::warm_delivery_classes` prepares evidence for `delivery_proofs` and `delivery/classify.rs::classify` attributes contributors. Expose a reason when a scoped item has no in-scope delivery.

- E1. Native scoped merge-close fixture.

## Reuse

Reuse `Observation::work_paths`, `Landed::keeps`, and the card parsing and pinned blob lookup behind `spec_gate::packet`.

## Tests

- X1. E1, changed. cargo target plangraph_cli::keeper_policy::refresh_preview::scope::tests::scoped_preview_pages_only_current_eligible_keys_and_reuses_prefetch. Asserts B1's observable result. A landing bearing only a copied trailer on unrelated code leaves the scoped lane open and names the refusal. Landing authored work on a scoped path closes it. A matching bookkeeping fragment alone or an unreadable scope leaves it open.

## Non-goals

Proposed follow-up MERGE-CLOSE-UNSCOPED-LANE-DELIVERY-EVIDENCE establishes authoritative path evidence for older lanes without a pinned spec.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A landing bearing only a copied trailer on unrelated code leaves the scoped lane open and names the refusal. Landing authored work on a scoped path closes it. A matching bookkeeping fragment alone or an unreadable scope leaves it open. | X1 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
