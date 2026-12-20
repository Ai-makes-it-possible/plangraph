# ITEM-CATEGORY-RANKED

- plan_source: Keeper item `plangraph:ITEM-CATEGORY-RANKED` (Keeper digest, D-6686, D-7088, router rules 3.59 and 3.76).
- base commit: `e75569ca3`.
- card SHA-256: `adf0b289376e77cbb5c9059c4fbda3ef819ba45757216c43dc9ef6bf57df0d9d`.
- tree SHA-256: `a9c288833ae3dd1320b4d72c5b5fff28dfbc908b00f3bf8cd413197a5fd9030f`.
- evidence_after_deploy: Record activation revision, classified and uncategorized totals, seven days of per-category merge and ready counts, and any 48-hour alerts before deciding on a reserved share.

## Objective

Rank eligible Keeper items by each project's configured category order across ready, feeder and the web table.

## Decision sources

Seed project order from the digest as speed, efficiency-tokens, efficiency-quality, reliability, security, network, ui-ux, feature and cleanup. Null is reported as uncategorized and ranks last. Keep the current numeric priority regime in rule 3.59 (D-6375 as amended). The category experiment supplies a distinct comparator field. Rank after existing live PR and CI repair classes and before effective priority from existing inheritance, then use oldest created timestamp and item key as deterministic ties. Preserve all admission, overlap and repair rules. Apply this order before ready truncation and before feeder seed selection. Within a batch, existing relatedness rules may fill a seed after it is selected. Category sorting is the web default; explicit user sort and filter settings continue to work (`src/plangraph/views.py::ready`, `rust/plangraph-cli/src/feeder/selection.rs::eligible`, `rust/plangraph-cli/src/feeder/selection.rs::effective`, `src/plangraph/web/page_table_model.js`).

## State and ownership

Keeper owns a per-project catalog and one versioned permutation of all registered category keys. Adding a unique canonical slug appends it in the same transaction. Reordering checks the previous revision and validates an exact complete permutation. Unknown, duplicate or cross-project entries fail atomically. Editing the nullable item category validates project and category under the same item and rank snapshot. Integrate category into define (including batch), definition edit and read responses before publishing. Persist event/provenance for category mutation and backfill using existing Keeper owner and audit semantics. Use the native migration registry defined in IMPROVE-INVESTIGATION-RECORD. Seed existing projects idempotently and leave old items nullable until an authorized dry-run backfill is reviewed. Rollback of the experiment disables category precedence with the recorded policy switch and retains category data.

## Call paths

Serve catalog add, order and item category operations through the installed authenticated Keeper principal and existing project management rights. Port the touched define and edit composition and independent ready selector from Python to Rust. Delete their replaced bodies with one call line per touched Python file, retaining compatible responses and existing checks through the native bridge from the investigation migration item. Ready API and CLI, feeder task decode and ranking, and snapshot projection consume the same rank version. Keep raw rank scoped by project and report category on each row. For mixed-project lists, compare ordinal rank then effective priority across projects. Transport failures must not silently turn explicit categories into null (`src/plangraph/keeper/store_create.py::create_items`, `src/plangraph/keeper/store_create.py::edit_definition`, `src/plangraph/keeper/store_read.py::ready_data`, `rust/plangraph-cli/src/feeder/selection.rs::decode_task`).

Render a category column, category filters and a ranked project catalog above the existing table. Mount a Rust browser component from the existing template at the current table controls and rows. Keep graph and other panels on their existing entry points. Build the WebAssembly and generated browser bindings with the locked web target, then embed both as build artifacts in the existing single-file publication. Port final template assembly to a Rust subcommand and use one call line after deleting that Python assembly. The generated component owns category-aware ordering of the existing table rows and composes with the legacy table preferences. Keep generated JavaScript out of tracked sources and fail publication if the enabled category view lacks its matching bundle. The drag action and equivalent keyboard movement submit the same order-and-revision operation using authenticated Keeper interaction. Reload on conflict before letting the user retry. Read-only viewers can sort and filter without gaining write authority. Preserve existing table sorting preferences and apply the new default only when none was set (`src/plangraph/render.py::render`, `src/plangraph/web/page_template.html`, `src/plangraph/web/page_table_model.js`, `docs/contract/keeper-contract-v1.json`).

## Reuse

Use existing inherited priority, feeder repair classes, project auth and table state. Backfill nonterminal items with versioned key and track rules, then send only unclassified candidates to the approved inexpensive classification pass. Require sampled review and per-row source and expected revision on apply. Keep any concurrent human edit.

## Tests

- `category_ready_and_feeder_rank_after_repair_before_priority` drives actual ready truncation and feeder selection with repair, inherited priorities, nulls, equal timestamps and two projects.
- `category_order_and_backfill_are_versioned_and_project_scoped` drives create, edit, CLI and API, web reorder intent, stale order conflicts, per-item review and concurrent edit protection.
- `category_table_preserves_filters_and_experiment_reports_starvation` drives the Rust web model and browser binding for drag, keyboard, manual sort and filter. Feed seven UTC days of receipts including shortages and uncategorized rows. Count landed Plan-Item merges per category/day at category-at-merge, plus ready waiting by category, using existing merge/ready inputs. A category with ready items and no merge for 48 hours alerts once until recovery.

## Non-goals

Reserved shares before the experiment is read, reprioritizing numeric values, inferring categories for terminal history, a new web app or a Node source change.

## Acceptance

Run the two card suites, build the browser component for its installed target and exercise drag order via the deployed page with two users on the same revision. Start a bounded seven-day experiment under rule 3.76 and report results plus the separate routing decision on any reserved share.
