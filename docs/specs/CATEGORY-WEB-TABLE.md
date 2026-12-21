# CATEGORY-WEB-TABLE

- plan_source. Supplied keeper digest for `plangraph:CATEGORY-WEB-TABLE` in batch sb19-1102. SHA-256 of the reviewed input eb67f1c7dbb072dc87f4f45ddfdead6f26569346ce75a7655cde40d03446131b
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 5f250d8ac25ffa592d5492d5ae0f1021d5891fc9b1d3ba73150604624a80185d
- tree SHA-256. c56842d884605f91bedba366ae55056c2147c28c85cb2bdee42be4e478d20f31
- evidence_after_deploy. Publish an authorized snapshot fixture containing ranked and uncategorized rows and record browser and URL readback.

## Objective

Render a read-only category column, filters and rank order from the published Keeper snapshot.

## Decision sources

**Claim status: UNCLAIMABLE.** CATEGORY-RANK-CORE wire contract and native publisher entry required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

CATEGORY-RANK-CORE is the wire dependency. It emits the explicit numeric tail rank and catalog revision for versioned snapshots. Unversioned snapshots use the legacy display. ITEM-CATEGORY-RANKED remains the umbrella; its amended scope delegates `rust/item-category-web`, workspace registration and the read-only browser panel to this slice. Use that crate and its planned renderer rather than creating another crate.

## State and ownership

Use the core category, rank, effective priority, priority source, catalog and uncategorized-count fields. Default category-enabled sort uses the Keeper comparator and retains default/explicit sort separation. Apply explicit sort first and use the same Keeper tie-break. Catalog-derived category filters include uncategorized rows and round-trip in the URL. Category updates refresh the current model without clearing user filters.

## Call paths

The existing published page is assembled by `src/plangraph/render.py::render` with `src/plangraph/web/page_template.html:1`. Bind the approved Rust renderer, locked browser target and publication/deploy callers in the umbrella prerequisite. The Rust component mounts only the category-enabled table and ranks the snapshot through the single model. Do not claim until the dependency is active, the wire contract verified and the actual publisher files named.

- E1. Exercise `category_table_uses_rank_priority_and_age` at its entry point described below.
- E2. Exercise `category_table_uses_catalog_and_uncategorized_bucket` at its entry point described below.
- E3. Exercise `category_filter_round_trips_on_published_page` at its entry point described below.

## Reuse

Use CATEGORY-RANK-CORE's category payload and the existing page behavior documented by `src/plangraph/web/page_table_model.js:1`, `src/plangraph/web/page_ui_filters.js:1` and `src/plangraph/web/page_model.js:1`. Test the browser-visible output from the real publication entry.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target category_table::category_table_uses_rank_priority_and_age. Asserts B1's outcome. `rust/item-category-web/tests/category_table.rs` (new test, new file).
- X2. E2, changed. cargo target category_table::category_table_uses_catalog_and_uncategorized_bucket. Asserts B2's outcome. `rust/item-category-web/tests/category_table.rs` (new test, new file).
- X3. E3, changed. cargo target category_browser::category_filter_round_trips_on_published_page. Asserts B3's outcome. `rust/item-category-web/tests/category_browser.rs` (new test, new file).

## Non-goals

Publish the details in the focused category guide in the tree. Leave the shared Keeper guide outside this slice’s write set.

No browser mutation in this slice. Keep effective priority calculation in Keeper.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Load speed p8 and efficiency p10, then a reordered snapshot, and compare default and explicit sort output. | X1 |
| B2 | E2 | Show a new catalog entry, the published count and uncategorized tail order with the legacy fixture retained. | X2 |
| B3 | E3 | Launch the actual published page and exercise category filtering, reload and URL persistence with a legacy view as control. | X3 |

Run the card check from the checkout root.

```sh
# X1 category_table_uses_rank_priority_and_age
# X2 category_table_uses_catalog_and_uncategorized_bucket
# X3 category_filter_round_trips_on_published_page
if true; then printf '%s\n' 'UNCLAIMABLE - CATEGORY-RANK-CORE wire contract and native publisher entry required' >&2; exit 1; fi
```

The activation check must run each named executable case with its exact target and test filter and require a passing result for each X row before release.
After prerequisites land use cargo test --locked --manifest-path rust/Cargo.toml -p item-category-web --test category_table and cargo test --locked --manifest-path rust/Cargo.toml -p item-category-web --test category_browser. Exercise the published HTML, not a model-only surrogate.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. How should the Rust table mount reach the deployed page under D-7207? Options are land the umbrella's native renderer bootstrap first and integrate its locked Wasm asset, or approve a separate Rust renderer port with a complete publisher write set. Default is prerequisite renderer bootstrap and hold claim until its mount, build and deploy paths are named.
