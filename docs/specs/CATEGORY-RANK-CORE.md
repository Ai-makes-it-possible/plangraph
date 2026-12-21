# CATEGORY-RANK-CORE

plan_source. Supplied keeper digest for `plangraph:CATEGORY-RANK-CORE` in batch sb19-1102.
base commit. `00bd13543`.
card SHA-256. `a1d42d282b10a2d13951a87581502477506d8c40bef8d56ab714431860e330de`.
tree SHA-256. `c5bda73ac60a276db3067d798b1d315863c68f3dd233653dc15e64db10471b13`.
evidence_after_deploy. Record SQLite and PostgreSQL upgrade checks and one deployed readback showing a changed category order in all three consumers.

## Objective

Persist per-project category ordering in Keeper and expose one rank projection to ready, snapshot and feeder consumers.

## Decision sources

D-6826 slices the ITEM-CATEGORY-RANKED umbrella. Use wildcard default rows with an explicit project override and one Keeper-computed ordinal. This slice's proposed wire contract uses numeric tail rank for uncategorized rows and the digest's ready tie-break including unblocks and estimate. ITEM-CATEGORY-RANKED specified null tail rank, catalog revision and a simpler comparator. Reconcile the umbrella before implementation so CATEGORY-WEB-TABLE and CATEGORY-BACKFILL-LIVE get one contract. Preserve `docs/specs/PRIORITY-INHERIT-EFFECTIVE.md`'s numeric inheritance projection. The retained Round 2 category commit has the digest's twelve seeds in order: speed, efficiency-tokens, efficiency-quality, bug-fix, reliability, telemetry, security, network, planning, ui-ux, feature and cleanup. These seeds supersede the nine listed by the umbrella.

## State and ownership

Keeper owns a nullable category and a categories(project, name, rank) table with a unique name and rank per list. Add appends to the wildcard list. Reorder replaces one project's complete list atomically, validating the set and current revision. Resolve an item once against the applicable list. Missing or unknown values receive list length and contribute to the uncategorized count. Run migration and seeds idempotently on SQLite and PostgreSQL and preserve both in copy. Legacy snapshots lacking category fields retain legacy priority and order behavior.

## Call paths

Integrate with Keeper define, edit, import, ready, and snapshot publication. Current anchors include `src/plangraph/keeper/store_create.py::create_items`, `src/plangraph/keeper/store_create.py::edit_definition`, `src/plangraph/keeper/store_read.py::ready_data`, `src/plangraph/keeper/store_read.py::snapshot`, and `src/plangraph/keeper/store_create.py::import_items`. Sort the eligible ready group before limiting using category rank ascending, effective priority descending, creation oldest first, unblocks descending, estimate ascending, and key. Keep existing eligibility and ancillary groups. The feeder in `rust/plangraph-cli/src/feeder/selection.rs::pick_batch` applies its repair/live class first, then category rank, effective priority, age and key consistently for eligible rows and formed batches.

## Reuse

Use the inherited priority in `src/plangraph/keeper/store_read.py::ready_data` and existing feeder decode and grouping. Native Keeper storage and publication must be wired through the owning Rust path so all three consumers share one projection.

## Tests

| ID | Test | File | Status | Entry point and expected result |
| --- | --- | --- | --- | --- |
| E1 | `category_rank_ready_and_snapshot_read_same_order` | `rust/plangraph-cli/tests/category_rank.rs` | new | Serve an authenticated speed p8 and efficiency p10 case, reorder and read both projections again. |
| B1 | `category_rank_legacy_unknown_and_migrated_rows` | `rust/plangraph-cli/tests/category_rank.rs` | new | Upgrade both storage fixtures and copy into PostgreSQL, then verify legacy snapshot load and uncategorized count and tail rank. |
| B2 | `category_rank_reorder_is_complete_and_atomic` | `rust/plangraph-cli/tests/category_rank.rs` | new | Reject stale, missing and repeated project categories and show no partial change. |
| X1 | `feeder_orders_categories_after_class_before_priority` | `rust/plangraph-cli/tests/feeder_contracts.rs` | changed | Drive ready decode and actual batch picks across rank changes and ensure repair class remains first. |

## Non-goals

Keep browser writes, backfill, telemetry and reserved shares in their own items.

## Acceptance

Run from the checkout root.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test category_rank && \
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test feeder_contracts feeder_orders_categories
```



## Open questions

- Q1. Which category wire form should all consumers use? Options are this slice's numeric tail rank with an explicit legacy-absent distinction, or the umbrella's nullable rank and revision. Default is numeric tail rank plus the umbrella's catalog revision, pending agreement on compatibility.
- Q2. Where will the Keeper native migration, import and snapshot projection live? Options are extend the existing planned native migration boundary or schedule the frozen paths' Rust port first. Default is hold claim until the native endpoints, integration files and deployment ownership are added to this card.
