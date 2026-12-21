# CATEGORY-WEB-TABLE

- plan_source. Supplied keeper digest for `plangraph:CATEGORY-WEB-TABLE` in batch sb19-1102. SHA-256 of the reviewed input eb67f1c7dbb072dc87f4f45ddfdead6f26569346ce75a7655cde40d03446131b
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 4876f4d03253f6518bb170ebafbc748d89d9a7965268c7330d906474c9f8c46d
- tree SHA-256. 3ec68d73a89ed3791482cc22c1f98f4dd76c8f53ccbc1504ec389208836378cb
- evidence_after_deploy. Publish an authorized snapshot fixture containing ranked and uncategorized rows and record browser and URL readback.

## Objective

Render a read-only category column, filters and rank order from the published Keeper snapshot.

## Decision sources

**Claim status: UNCLAIMABLE.** CATEGORY-RANK-CORE wire contract and native publisher entry required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

CATEGORY-RANK-CORE is the wire dependency. It emits the explicit numeric tail rank and catalog revision for versioned snapshots. Unversioned snapshots use the legacy display. ITEM-CATEGORY-RANKED remains the umbrella; its amended scope delegates `rust/item-category-web`, workspace registration and the read-only browser panel to this slice. Use that crate and its planned renderer rather than creating another crate.

## State and ownership

Use the core category, rank, effective priority, priority source, catalog and uncategorized-count fields. Default category-enabled sort uses the Keeper comparator and retains default/explicit sort separation. Apply explicit sort first and use the same Keeper tie-break. Catalog-derived category filters include uncategorized rows and round-trip in the URL. Category updates refresh the current model without clearing user filters.

## Call paths

The existing published page is assembled by `src/plangraph/render.py::render` with `src/plangraph/web/page_template.html:1`. Use ITEM-CATEGORY-RANKED’s bundle contract and read-only verification command. The table slice writes `<div id="category-table-root"></div>` followed immediately by `<!-- category-table-bundle -->` in the legacy template. Keep the existing table usable when the bundle is disabled. Build the table library with locked Cargo for `wasm32-unknown-unknown` and run the matching locked wasm-bindgen CLI with `--target no-modules --out-name category_table` to generate the local JavaScript glue and Wasm blob. The chosen versions must agree with Cargo.lock and a mismatch fails packaging. The Rust component mounts only the category-enabled table and ranks the snapshot through the single model. Do not claim until the dependency is active, the wire contract verified and the actual publisher files named.

- E1. Exercise `category_table_uses_rank_priority_and_age` at its entry point described below.
- E2. Exercise `category_table_uses_catalog_and_uncategorized_bucket` at its entry point described below.
- E3. Exercise `category_filter_round_trips_on_published_page` at its entry point described below.

## Bundle production and release

The table release builder owns artifact generation. Run the scoped host Rust packager `category-table-bundle --revision REV --glue FILE --wasm FILE --out DIR` after browser and packager checks on the candidate. It generates one self-contained `category-table.js` from the produced glue, embedded Wasm bytes and the single mount bootstrap. Emit its sibling `manifest.json` as the closed `category-table-v1` schema defined by ITEM-CATEGORY-RANKED. The packager uses the checked-out full commit ID and byte digest. It stages both files together in a temporary sibling directory and publishes the complete revision directory atomically into the render host’s installed bundle root. Build and deployment are release steps, not assets committed to Git. Inspect the exact code revision in the existing render CI gate, then require `plangraph verify-category-bundle --revision REV --dir DIR` and the published-page browser test before enabling the verified revision with `PLANGRAPH_CATEGORY_TABLE=1`. Refusals retain the installed page.

## Reuse

Use CATEGORY-RANK-CORE's category payload and the existing page behavior documented by `src/plangraph/web/page_table_model.js:1`, `src/plangraph/web/page_ui_filters.js:1` and `src/plangraph/web/page_model.js:1`. Test the browser-visible output from the real publication entry.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target category_table::category_table_uses_rank_priority_and_age. Asserts B1's outcome. `rust/item-category-web/tests/category_table.rs` (new test, new file).
- X2. E2, changed. cargo target category_table::category_table_uses_catalog_and_uncategorized_bucket. Asserts B2's outcome. `rust/item-category-web/tests/category_table.rs` (new test, new file).
- X3. E3, changed. cargo target category_browser::category_filter_round_trips_on_published_page. Asserts B3's outcome. `rust/item-category-web/tests/category_browser.rs` (new test, new file).

- X4. E3, changed. cargo target category_bundle::category_bundle_binds_generated_assets_to_release_revision. Asserts B4's outcome. `rust/item-category-web/tests/category_bundle.rs` (new test, new file).

## Non-goals

Publish the details in the focused category guide in the tree. Leave the shared Keeper guide outside this slice’s write set.

No browser mutation in this slice. Keep effective priority calculation in Keeper.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Load speed p8 and efficiency p10, then a reordered snapshot, and compare default and explicit sort output. | X1 |
| B2 | E2 | Show a new catalog entry, the published count and uncategorized tail order with the legacy fixture retained. | X2 |
| B3 | E3 | Launch the actual published page and exercise category filtering, reload and URL persistence with a legacy view as control. | X3 |
| B4 | E3 | Assemble the generated components, verify the exact schema and revision, and reject a mismatched artifact before installation. | X4 |

Run the card check from the checkout root.

```sh
# X4 category_bundle_binds_generated_assets_to_release_revision
# X1 category_table_uses_rank_priority_and_age
# X2 category_table_uses_catalog_and_uncategorized_bucket
# X3 category_filter_round_trips_on_published_page
if true; then printf '%s\n' 'UNCLAIMABLE - CATEGORY-RANK-CORE wire contract and native publisher entry required' >&2; exit 1; fi
```

The activation check must run each named executable case with its exact target and test filter and require a passing result for each X row before release.
After prerequisites land use cargo test --locked --manifest-path rust/Cargo.toml -p item-category-web --test category_table and the exact category_browser and category_bundle cases. Exercise the published HTML, not a model-only surrogate.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. What exact installed release directory should the render host use for `PLANGRAPH_CATEGORY_BUNDLES`? Options are the configured verified release root or an approved dedicated directory governed by the same release owner. Default is the existing verified release root. Confirm it and the producer’s accepted revision before enabling publication.
