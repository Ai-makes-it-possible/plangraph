# FEEDER-ORDER-USES-PLAN-WAVE-AND-UNBLOCKS-COUNT

- plan_source. Supplied item contract in spec batch sb6. D-6962, D-6965 and cross-family plan review of November 26. SHA-256 of the supplied title ffa6b99487a30ec8548327dd227805dae8bd0c7db669835c0476e43b569d82a8
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 34b635cde46371e71fed129c4bdd9f21dd81a28d89fac6c8ad6988c641d7b673
- tree SHA-256. 938854ce18e5fa57eaeb0f77821d2ed032887f354f5ed0dd81bca61ad556900b
- evidence_after_deploy. Release installation only. Keep a single fixture that proves identical rank from both public read paths.

## Objective

Use one Rust ready ordering for the Keeper view and feeder, with plan wave and unblocks resolving effective-priority ties.

## Decision sources

feeder/selection.rs::eligible currently compares class, effective priority, creation timestamp and key. Keeper store_read.py::ready_data returns a full-graph unblocks map from views.py::unblocks but the ready view uses its own order. Source wave only from a structured link to an accepted plan at a verified revision, joining by full item key. Apply class, effective priority descending, wave ascending, unblocks descending, created_at ascending, key ascending. The separate category item affects the comparator insertion point and must resolve the cross-item question before joint enablement.

## State and ownership

Compute one revision-bound ready projection after entitlement and eligibility and before display/admission limits. Carry optional wave and full-graph unblocks count, preserve exclusion groups and report the rank tuple when a ranked candidate is skipped. Missing wave and true zero unblocks are distinct from missing input. The Keeper owns authoritative graph/source rows, and the feeder consumes the same ordered rank facts. A running overlap or excluded Keeper item does not become eligible through its rank.

## Call paths

- E1. Make the planned category ready module the single Rust projection and comparator. Keeper ready text and JSON use that projection via the existing native bridge boundary. Confirm the planned bridge is present before writing. Any necessary remaining Python is deletion and one Rust call within D-7358, only by the approved valve.
- E2. feeder/form.rs::ready and ready_for_project pass the same facts to feeder/selection.rs::eligible for live ticks and manual proposals, and skip records include the same rank. Reuse the shared Rust comparator where local candidate re-ranking is required.

## Reuse

Use Keeper's existing unblocks graph computation through its structured ready projection and preserve existing class and effective-priority semantics. Order this item with ITEM-CATEGORY-RANKED and the goal/caps spec. Shared write paths require an explicit sequence and a rebase after the prerequisite.

## Tests

- X1. E1, changed. cargo target item_categories::keeper_feeder_rank_agree_for_accepted_plan_waves. Asserts B1's result. One fixture covers equal priority, earlier wave, equal wave with higher unblocks, missing or ambiguous source, age and deterministic key ties in ready JSON and text.
- X2. E2, changed. cargo target feeder_batches::earlier_wave_then_more_unblocks_reaches_the_batch_first. Asserts B2's result. Assert matching batch seed and proposal order and exact rank in an overlap skip, while a higher-priority item or repair still follows agreed precedence.

## Non-goals

Reassigning item priority, rewriting plan sources or deploying a new service is outside scope.

Use Rust for behavior and tests. Apply D-7207 and use the D-7358 owner valve only to unblock a merge, limited to at most 10 changed Python lines per PR for deletions and one-line Rust calls.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test item_categories && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test feeder_batches`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One fixture covers equal priority, earlier wave, equal wave with higher unblocks, missing or ambiguous source, age and deterministic key ties in ready JSON and text. | X1 |
| B2 | E2 | Assert matching batch seed and proposal order and exact rank in an overlap skip, while a higher-priority item or repair still follows agreed precedence. | X2 |

## Open questions

- How does the new tie-break order compose with project category ranking? Default: class, category, effective priority, wave, unblocks, age, key where options are in force. Option: apply effective priority before category if the owner confirms the override.
- Which serialized source link/revision supplies wave? Default: consume a validated accepted-plan key-to-wave projection from the native ready producer. Option: use an equally authoritative structured link parser if it already exists by dispatch.
- Where should items with missing wave sit? Default: after verified waves with the same class, category and priority. Option: separate ranked and unranked plan groups if the owner requires display isolation.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
