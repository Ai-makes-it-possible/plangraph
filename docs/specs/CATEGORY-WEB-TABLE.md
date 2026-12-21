# CATEGORY-WEB-TABLE

plan_source. Supplied keeper digest for `plangraph:CATEGORY-WEB-TABLE` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `6ce696395508659b42e34890448a0e4b959ed183df73f4b682c5f2aa86047b29`.
tree SHA-256. `70a8f43774fff8e5384707e332b144702edfdf4f0d8c8c582817fe4a0d8e259d`.
evidence_after_deploy. Publish an authorized snapshot fixture containing ranked and uncategorized rows and record browser and URL readback.

## Objective

Render a read-only category column, filters and rank order from the published Keeper snapshot.

## Decision sources

D-6826 and CATEGORY-RANK-CORE own the data. ITEM-CATEGORY-RANKED proposed a Rust browser panel and included reorder. This slice keeps the native browser direction and leaves reorder to CATEGORY-WEB-SAVE. The digest's category rank, effective priority and age default replaces the unranked table default for category-enabled snapshots. A user-selected sort remains primary and the Keeper comparator provides ties.

## State and ownership

Use the published list, category_rank, effective_priority, priority_via and uncategorized count. Build filter options from the supplied catalog plus the uncategorized bucket. Apply stored category ranks and the Keeper tie-break fields. Preserve user-selected sort and filter on refresh and encode category filtering using the published table URL contract. Legacy snapshots retain the existing table.

## Call paths

The current snapshot publication uses `src/plangraph/render.py::render` and mounts the web in `src/plangraph/web/page_template.html:1`. The proposed Rust component owns the category-enabled table mount and reuses the published snapshot envelope and the sort and URL contract in `src/plangraph/web/page_table_url.js:1`. Its asset build and publisher need to be planned with the umbrella's native renderer boundary before implementation.

## Reuse

Use CATEGORY-RANK-CORE's category payload and the existing page behavior documented by `src/plangraph/web/page_table_model.js:1`, `src/plangraph/web/page_ui_filters.js:1` and `src/plangraph/web/page_model.js:1`. Test the browser-visible output from the real publication entry.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `category_table_uses_rank_priority_and_age` | `rust/pg-category-table/tests/category_table.rs` | new | Load speed p8 and efficiency p10, then a reordered snapshot, and compare default and explicit sort output. |
| B1 | `category_table_uses_catalog_and_uncategorized_bucket` | `rust/pg-category-table/tests/category_table.rs` | new | Show a new catalog entry, the published count and uncategorized tail order with the legacy fixture retained. |
| X1 | `category_filter_round_trips_on_published_page` | `rust/pg-category-table/tests/category_browser.rs` | new | Launch the actual published page and exercise category filtering, reload and URL persistence with a legacy view as control. |

## Non-goals

No browser mutation in this slice. Keep effective priority calculation in Keeper.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-category-table --test category_table && \
cargo test --locked --manifest-path rust/Cargo.toml -p pg-category-table --test category_browser
```



## Open questions

- Q1. How should the Rust table mount reach the deployed page under D-7207? Options are land the umbrella's native renderer bootstrap first and integrate its locked Wasm asset, or approve a separate Rust renderer port with a complete publisher write set. Default is prerequisite renderer bootstrap and hold claim until its mount, build and deploy paths are named.
