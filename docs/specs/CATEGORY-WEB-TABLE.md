# CATEGORY-WEB-TABLE

- plan_source. Supplied keeper digest for `plangraph:CATEGORY-WEB-TABLE` in batch sb19-1102. SHA-256 of the reviewed input eb67f1c7dbb072dc87f4f45ddfdead6f26569346ce75a7655cde40d03446131b
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 822b417a5a3722af6e84aedf2edb8f5bbceafb32da9e3df15554f1a3700d6941
- tree SHA-256. f762fd4aacce204a1455585b0b352b29ecb47c9651c39816a89410bc9f14f9ac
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
- E3. Exercise `category_filter_round_trips_on_published_page` through the publisher.
- E4. Build a private release candidate and install it through the native verifier gate.

## Bundle production and release

The table release builder owns artifact generation. Run the scoped host Rust packager `category-table-bundle --revision REV --glue FILE --wasm FILE --out STAGE` to construct a candidate for the checked-out full commit ID. Write the self-contained `category-table.js` from the generated glue, inline Wasm bytes and mount bootstrap, plus its sibling `manifest.json` with the digest of those bytes. Follow ITEM-CATEGORY-RANKED's closed bundle schema. Build into a fresh private stage on the same filesystem as the installed root, outside its revision lookup paths.

Use the same bounded binary's `install --revision REV --staged STAGE --root ROOT --plangraph BIN` entry in the release procedure. Supply the trusted installed publisher as an absolute path. The installer must call `BIN verify-category-bundle --revision REV --dir STAGE` and require success before making any entry at `ROOT/REV`. Use that verifier as the single implementation of bundle validation. Keep the stage under the release owner's exclusive control through verification and promotion. Atomically rename the exact verified directory to the revision path with no replacement. A failed verification, conflicting destination, or failed promotion leaves the existing installed revisions and published page intact. Release never copies or edits files at the final path. Document this sequence in the focused category guide.

Use the existing render CI gate for the exact code revision, and require the published-page browser test before first enabling `PLANGRAPH_CATEGORY_TABLE=1`. Every later installation still verifies before promotion, including while category publication is already enabled. A subsequent render only loads the full export revision and rechecks the installed bundle through the same native validator.

## Reuse

Use CATEGORY-RANK-CORE's category payload and the existing page behavior documented by `src/plangraph/web/page_table_model.js:1`, `src/plangraph/web/page_ui_filters.js:1` and `src/plangraph/web/page_model.js:1`. Test the browser-visible output from the real publication entry.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target category_table::category_table_uses_rank_priority_and_age. Asserts B1's outcome. `rust/item-category-web/tests/category_table.rs` (new test, new file).
- X2. E2, changed. cargo target category_table::category_table_uses_catalog_and_uncategorized_bucket. Asserts B2's outcome. `rust/item-category-web/tests/category_table.rs` (new test, new file).
- X3. E3, changed. cargo target category_browser::category_filter_round_trips_on_published_page. Asserts B3's outcome. `rust/item-category-web/tests/category_browser.rs` (new test, new file).

- X4. E4, changed. cargo target category_bundle::category_bundle_binds_generated_assets_to_release_revision. Asserts B4's outcome. `rust/item-category-web/tests/category_bundle.rs` (new test, new file).

## Non-goals

Publish the details in the focused category guide in the tree. Leave the shared Keeper guide outside this slice’s write set.

No browser mutation in this slice. Keep effective priority calculation in Keeper.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Load speed p8 and efficiency p10, then a reordered snapshot, and compare default and explicit sort output. | X1 |
| B2 | E2 | Show a new catalog entry, the published count and uncategorized tail order with the legacy fixture retained. | X2 |
| B3 | E3 | Launch the actual published page and exercise category filtering, reload and URL persistence with a legacy view as control. | X3 |
| B4 | E4 | Build the generated components into a private stage and exercise the real install entry with the umbrella verifier. A good stage appears at the final revision path only after verification. A refused stage stays invisible even with publication enabled, and a conflicting installation preserves the prior revision. | X4 |

Run the card check from the checkout root.

```sh
# X4 category_bundle_binds_generated_assets_to_release_revision
# X1 category_table_uses_rank_priority_and_age
# X2 category_table_uses_catalog_and_uncategorized_bucket
# X3 category_filter_round_trips_on_published_page
if true; then printf '%s\n' 'UNCLAIMABLE - CATEGORY-RANK-CORE wire contract and native publisher entry required' >&2; exit 1; fi
```

The activation check must run each named executable case with its exact target and test filter and require a passing result for each X row before release.
After prerequisites land use cargo test --locked --manifest-path rust/Cargo.toml -p item-category-web --test category_table and the exact category_browser and category_bundle cases. Exercise the published HTML. In X4, install with the real verifier from the separately built umbrella package and assert both exit results and directory visibility. A verifier refusal must exercise the production install entry. A controlled verifier subprocess can additionally observe that the final path is absent at verification time. The activation amendment pins the build and trusted binary path before running X4.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. What exact installed release directory should the render host use for `PLANGRAPH_CATEGORY_BUNDLES`? Options are the configured verified release root or an approved dedicated directory governed by the same release owner. Default is the existing verified release root. Confirm it and the producer’s accepted revision before enabling publication.
