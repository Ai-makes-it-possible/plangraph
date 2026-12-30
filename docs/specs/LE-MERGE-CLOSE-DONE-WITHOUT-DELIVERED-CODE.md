# LE-MERGE-CLOSE-DONE-WITHOUT-DELIVERED-CODE

- plan_source. Supplied item plangraph:LE-MERGE-CLOSE-DONE-WITHOUT-DELIVERED-CODE, priority 8, review tier high. SHA-256 5473dd62888d4b4eb632e7418ba7f781bcef96d2e6258ea17d86632f68ee793c of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. dbe669326bd2a53fb562dd0d7c06f12e3b4931ff0a95db4bbff23ff93eb5b643
- tree SHA-256. fe75a3c88851ac9058756430483734519e58e68709c4b92c0bc9b6cbc910321d
- evidence_after_deploy. After authorized Keeper rollout retain native preview/apply and manual refusal receipts plus the matching delivery proof. Independently verify the historical incident’s lane scope before any corrective Keeper action.

## Objective

Automatic and manual merge-evidence closes require an item’s authored surviving delivery on a trusted lane or done-criteria path.

## Decision sources

`claim_landings.rs::Observation::delivery_names` identifies any non-spec contribution. `delivery/classify.rs::Landed::keeps` attributes surviving work, and `delivery/manual.rs::classify` uses the separate claim-cache projection. Both must require a scope that predates the alleged delivery. The supplied historical lane predates spec packets; a copied trailer cannot establish its own scope.

Fetched main 43b11372 changes `spec/prerequisite_git.rs::Inventory::whole_set_card` and packet verification. Use fetched main’s Inventory::packet_blobs to distinguish absent and incomplete, and validate all three pinned bytes before taking card scope. The base’s whole_set_card alone conflates absent and incomplete. Preserve native spawner claim and snapshot changes.

## State and ownership

For a default-branch landing use its first protected-parent commit as the scope revision, including the first parent of a squash/linear commit. For a multi-part landed train use the verified landing boundary’s protected first parent for all contributors. For unlanded manual candidates use the independently pinned protected base from the verified lane/GO evidence and require the matching default-branch landing before proving merged delivery. An error or absent authoritative base fails closed. From that immutable base, all three regular spec blobs plus valid project/card bind the expected scope. Any canonical member present but incomplete, unreadable or invalid packet refuses; entirely absent triplet permits legacy lookup only. For legacy use structured repository-relative done-criteria files when pinned by the Keeper item definition, or the diff of independently pinned reviewed lane base/head with accepted provenance. Never derive the expected scope from the same alleged contributor’s trailer or paths and never parse arbitrary note prose as authority. If no trustworthy legacy scope is available, leave the item open for owner-provided scope under existing gates. Cache by repository, protected base, item and lane-proof identity.

## Call paths

Factor one qualifier for `delivery/classify.rs` and `delivery/manual.rs`/`claim_landings.rs::project`. Require the matching exact Plan-Item trailer and overlap with trusted file paths or explicit component-boundary directory scopes. Filter the survival check to the relevant changed paths; keep existing landing topology, immutable reads and claim-cache completeness behavior. Exclude the item triplet and bookkeeping fragments while allowing scoped tests/docs that actually deliver the item. Map missing scope or overlap through `report.rs::refusal_gate` and manual refusal as `scoped_delivery_missing` with item key and reason subtype. Preserve unrelated proof modes and existing deployment, permission and state gates.

- E1. Native automatic preview and apply.
- E2. Manual GO/work close through claim-cache projection.

## Reuse

Use `Observation::work_paths`, `Landed::keeps`, current pinned inventory/card API, existing lane review/claim pins and refusal report surface.

## Tests

- X1. E1, changed. cargo target plangraph_cli::keeper_policy::refresh_preview::scope::tests::scoped_preview_pages_only_current_eligible_keys_and_reuses_prefetch. Asserts B1's observable result. Add real local graph fixture for copied trailer train fix, positive delivered path and legacy accepted-lane diff. Cover absent legacy evidence, malformed/incomplete spec, bookkeeping-only, relevant work removed during merge, and irrelevant same-prefix paths.
- X2. E2, changed. cargo target plangraph_cli::keeper_policy::refresh_preview::scope::tests::delivery::manual_rejects_unrelated_plan_item_trailers. Asserts B2's observable result. Drive the manual GO/work hook using fixture `trailers/manual.rs`; ensure unrelated train fix, missing scope and copied trailer cannot close, and the real scoped path does.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

This item changes delivery proof, not general manual decision authority over administrative closures.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Unrelated contributor or untrusted scope leaves item open with refusal; verified surviving authored paths close, including an independently scoped legacy lane. | X1 |
| B2 | E2 | Manual proof follows the same path rule and refusal. | X2 |

## Dispatch prerequisites

- Held at dispatch false

## Open questions

Verify which existing structured definition or reviewed evidence carries the historical lane’s independent path scope. If neither is available the guard still refuses the copied trailer and pending owner scope is surfaced. The spec correction does not reopen any live item.
