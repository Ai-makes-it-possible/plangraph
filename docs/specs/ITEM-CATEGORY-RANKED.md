# ITEM-CATEGORY-RANKED

- plan_source. Keeper item `plangraph:ITEM-CATEGORY-RANKED`, D-6686, D-7088, rules 3.59 and 3.76. SHA-256 of the reviewed umbrella input b37385763462cecaa9e84874b9ec6a0a4f93bb1b78b641879f4cb53d959ec682
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 4c6ba1bf532a58d64acc4e8dff9ffc902ccf50dc959f9f452251400358f1427c
- tree SHA-256. 616b39d39e647f54be3b181f71f8c02ea1e137ff2a8837c6549a7cde98e1204c
- evidence_after_deploy. Record activation revision, classified and uncategorized totals, seven days of per-category merge and ready counts, and any 48-hour alerts before deciding on a reserved share.

## Objective

Publish the native category page and observe the ranked-item experiment using the single Keeper projection.

## Decision sources

CATEGORY-RANK-CORE is the sole owner of the native migration, catalog and item operations, rank projection, ready and feeder comparator, and published category wire. Its twelve-seed list, catalog revision and numeric tail rank supersede the old umbrella design. CATEGORY-BACKFILL-LIVE owns the batch and its concurrent-edit fence. CATEGORY-WEB-TABLE owns the crate, workspace registration and mount. CATEGORY-WEB-SAVE owns any authorized browser mutation. The umbrella delivers only the native publisher boundary and read-only experiment observation.

## State and ownership

The publisher consumes versioned snapshots and staged component assets and preserves the prior output on mismatch. It neither writes Keeper data nor computes rank. The experiment consumes the accepted rank and existing merge receipts. Report ready and merge counts by category per UTC day, uncategorized rows and a starvation alert after 48 hours of ready work without a merge. Emit one alert until recovery. Preserve the existing category-at-merge provenance and numeric priority.

## Call paths

Add native publication through the Rust dispatch in `rust/plangraph-cli/src/main.rs` and the scoped publisher module, with fixtures independent of the live catalog. Keep the frozen renderer `src/plangraph/render.py::render` outside the write set. CATEGORY-WEB-TABLE integrates staged assets after the publisher boundary lands. Register the independent `category_experiment` observer at the Rust command dispatch and run it through the existing oversight timer after core becomes active and the required inputs are available. Keep existing operation and host guides at or below their current lengths by replacing relevant sentences with a link to the category publisher guide.

- E1. Publish an uncategorized legacy snapshot without requesting a category bundle.
- E2. Assemble a native page for a versioned snapshot with staged assets.
- E3. Run the existing oversight observation path against the seven-day category experiment fixture.

## Reuse

A legacy no-growth ceiling records a file already above the 400-line guidance at the pinned base. In that file make only in-place replacements or extractions, with no net growth. Keep added behavior in the scoped bounded files. A lower specific ceiling in the tree governs a file being split by this slice.

Consume published snapshots and existing merge receipts. Before umbrella closure, read back CATEGORY-RANK-CORE’s catalog mutations, compatibility and comparator proof, the backfill result and browser publication evidence. Obtain a separate operator decision before any reserved share or browser write.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target item_categories::category_publisher_keeps_legacy_snapshot_without_bundle. Asserts B1's outcome. `rust/plangraph-cli/tests/item_categories.rs` (new test, new file).
- X2. E2, changed. cargo target item_categories::category_publisher_embeds_bound_table_assets. Asserts B2's outcome. `rust/plangraph-cli/tests/item_categories.rs` (new test, new file).
- X3. E3, changed. cargo target item_categories::category_experiment_reports_starvation. Asserts B3's outcome. `rust/plangraph-cli/tests/item_categories.rs` (new test, new file).

## Non-goals

Reserved shares before the experiment is read, reprioritizing numeric values, inferring categories for terminal history, a new web app or a Node source change.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A legacy snapshot publishes without the category bundle and the legacy table remains usable. | X1 |
| B2 | E2 | The native publisher binds the category assets to the schema version and refuses incompatible assets without replacing the prior page. | X2 |
| B3 | E3 | Seven UTC days of receipts produce daily merge and ready totals and one starvation alert after 48 hours until recovery. | X3 |

Run the card check from the checkout root.

```sh
sh -ec '
run() {
  row=$1; test_name=$2; shift 2
  output=$(cargo test --locked --manifest-path rust/Cargo.toml "$@" "$test_name" -- --exact --format pretty --color never) || { printf "%s\n" "$output"; return 1; }
  printf "%s\n" "$output"
  printf "%s\n" "$output" | grep -Fxq "test $test_name ... ok" || { printf "%s missing passing result: %s\n" "$row" "$test_name" >&2; return 1; }
}
run X2 category_publisher_embeds_bound_table_assets -p plangraph-cli --test item_categories
run X3 category_experiment_reports_starvation -p plangraph-cli --test item_categories
'
```

For umbrella closure, record the live experiment and the CATEGORY-WEB-TABLE artifact and browser receipts. CATEGORY-WEB-SAVE supplies any separately authorized write proof.

Run the card’s separate heldout check as well as the main check.
