# FEEDER-ORDER-USES-PLAN-WAVE-AND-UNBLOCKS-COUNT

- plan_source. Supplied item contract in spec batch sb6. D-6962, D-6965 and cross-family plan review of November 26. SHA-256 of the supplied title ffa6b99487a30ec8548327dd227805dae8bd0c7db669835c0476e43b569d82a8
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. d371d44d7496c48aa13a4d9549831c224409920a8d131e1fde26000b08daed37
- tree SHA-256. f9e2ce7c8137bd577ceecfa3ae26238d769d45a6dc1d6e0760e6a0c5b31321b8
- evidence_after_deploy. Release installation only. Keep a single fixture that proves identical rank from both public read paths.

## Objective

Use one Rust ready ordering for the Keeper view and feeder, with plan wave and unblocks resolving effective-priority ties.

## Decision sources

feeder/selection.rs::eligible currently compares class, effective priority, creation timestamp and key. Keeper ready already orders equal effective priority by descending unblocks, then estimate and key (src/plangraph/views.py:287,303). The stable presentation sorts in src/plangraph/keeper/store_context.py:506,556 preserve that tie-break within equal groups. The order lacks feeder class, plan wave and creation time. store_read.py::ready_data also emits a full-graph unblocks map. Source wave only from a structured link to an accepted plan at a verified revision, joining by full item key. Apply class, effective priority descending, wave ascending, unblocks descending, created_at ascending, key ascending. The separate category item affects the comparator insertion point and must resolve the cross-item question before joint enablement.

## State and ownership

Compute one revision-bound ready projection after entitlement and eligibility and before display/admission limits. Carry optional wave and full-graph unblocks count, preserve exclusion groups and report the rank tuple when a ranked candidate is skipped. Missing wave and true zero unblocks are distinct from missing input. The Keeper owns authoritative graph/source rows, and the feeder consumes the same ordered rank facts. A running overlap or excluded Keeper item does not become eligible through its rank.

## Call paths

- E1. Extend the native ready projection and comparator delivered by CATEGORY-RANK-CORE through its keeper-policy rank-ready entry. Before dispatch, verify that its installed, authenticated Keeper ready text and JSON paths actually invoke that Rust projection, and that it ships the full-graph unblocks input and matching test target. If any is missing, return to the prerequisite owner for a Rust port and re-pin this card after it lands.
- E2. feeder/form.rs::ready and ready_for_project pass the same facts to feeder/selection.rs::eligible for live ticks and manual proposals, and skip records include the same rank. Reuse the shared Rust comparator where local candidate re-ranking is required.

## Reuse

Use Keeper's existing unblocks graph computation through its structured ready projection and preserve existing class and effective-priority semantics. CATEGORY-RANK-CORE must land its native ready module, test target and valid docs-map fragments covering both files before dispatch. It owns their creation. This item updates those files and their mapped documentation, after verifying the predecessor mappings. Sequence the shared feeder and Keeper guide changes after the reviewed CATEGORY-RANK-CORE implementation. ITEM-CATEGORY-RANKED owns publication and observation only. Re-pin this card after the core, ready contract tests and fragment paths land.

## Tests

Keep Core’s limits after it lands. Re-pin those files and use the smaller of its landed ceiling and this tree’s ceiling. Move the existing rank decoding and skip-rank assembly into `feeder/plan_wave.rs` before extending them. Keep one comparator in Core’s ready module. In the feeder parents, replace existing expressions with delegation or move helper code before registering the module. Preserve the existing `mod.rs` and `selection.rs` ceilings. Use the scoped `plan_wave` test children and move existing fixture helpers from either capped test parent before growing its registration. The two shared guides receive in-place pointers to the focused guide, with no net growth.

- X1. E1, changed. cargo target item_categories::plan_wave::keeper_feeder_rank_agree_for_accepted_plan_waves. Asserts B1's result. One fixture covers equal priority, earlier wave, equal wave with higher unblocks, missing or ambiguous source, age and deterministic key ties in ready JSON and text.
- X2. E2, changed. cargo target feeder_batches::plan_wave::earlier_wave_then_more_unblocks_reaches_the_batch_first. Asserts B2's result. Assert matching batch seed and proposal order and exact rank in an overlap skip, while a higher-priority item or repair still follows agreed precedence.

## Non-goals

Reassigning item priority, rewriting plan sources or deploying a new service is outside scope.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run the two exact named tests in the card and the independent legacy-priority heldout check.

Before applying code changes, verify the native predecessor mapping for the ready module and test with the committed docs-map checker. If the prerequisite omitted coverage, its owner adds the canonical fragments and revalidates before dispatch.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One fixture covers equal priority, earlier wave, equal wave with higher unblocks, missing or ambiguous source, age and deterministic key ties in ready JSON and text. | X1 |
| B2 | E2 | Assert matching batch seed and proposal order and exact rank in an overlap skip, while a higher-priority item or repair still follows agreed precedence. | X2 |

## Open questions

- How does the new tie-break order compose with project category ranking? Default: class, category, effective priority, wave, unblocks, age, key where options are in force. Option: apply effective priority before category if the owner confirms the override.
- Which serialized source link/revision supplies wave? Default: consume a validated accepted-plan key-to-wave projection from the native ready producer. Option: use an equally authoritative structured link parser if it already exists by dispatch.
- Where should items with missing wave sit? Default: after verified waves with the same class, category and priority. Option: separate ranked and unranked plan groups if the owner requires display isolation.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.

## Documentation coverage

These mappings are required from the prerequisite before dispatch. The prerequisite may already provide equivalent coverage through a serving glob. Verify the actual fragments and record their paths when re-pinning the card.

1. `rust/plangraph-cli/src/keeper_policy/category/ready.rs -> docs/KEEPER.md`
2. `rust/plangraph-cli/tests/item_categories.rs -> docs/KEEPER.md`
