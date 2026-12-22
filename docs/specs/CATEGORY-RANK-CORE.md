# CATEGORY-RANK-CORE

- plan_source. Supplied keeper digest for `plangraph:CATEGORY-RANK-CORE` in batch sb19-1102. SHA-256 of the reviewed input 4434ec6833627005bf264f461fbebbcaa06ba8c1a5897e36d666a9bf64d655a8
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 882d63302efce37eb620c9b7fe38763c08efe1a332352e7f919d5c6a85e3444c
- tree SHA-256. 66cd1cd4c8439f065ecfe5266416bb075327abf065b55a913fc9c5f4f6401a04
- evidence_after_deploy. Record PostgreSQL migration and history-preservation results, followed by a deployed category reorder reflected in ready, snapshot and feeder.

## Objective

Persist per-project category ordering in Keeper and expose one rank projection to ready, snapshot and feeder consumers. Capture merge-time category provenance for the experiment.

## Decision sources

**Claim status: UNCLAIMABLE.** Native PostgreSQL migration, Keeper transaction and snapshot projection required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

D-6826 delegates the sole catalog, migration, authenticated mutation, ready projection and feeder comparator implementation to CATEGORY-RANK-CORE. ITEM-CATEGORY-RANKED consumes these interfaces and owns no catalog writes. The supplied slice specifies wildcard default rows, one Keeper-computed numeric ordinal, and the ready tie-break including unblocks and estimate. Those explicit slice requirements supersede the umbrella’s nullable tail rank and simpler comparator. Keep the umbrella catalog revision as a separate wire field. The canonical default seed order is speed, efficiency-tokens, efficiency-quality, bug-fix, reliability, telemetry, security, network, planning, ui-ux, feature, cleanup. This supersedes the nine-name list in ITEM-CATEGORY-RANKED and governs backfill and web table consumers. Preserve PRIORITY-INHERIT-EFFECTIVE’s numeric projection. D-7209 retired SQLite copy (`docs/KEEPER.md:82`); validate the PostgreSQL upgrade and backup path.

## State and ownership

Keeper owns a nullable item category, `categories(project, name, rank)` with name and rank unique per catalog, and a separate `category_catalog_versions(project, revision)` row for each materialized list. Use a DB sequence for monotonic revisions. Effective lists without an override read `*` and its revision. `add-category` appends to `*` and every materialized project list in one transaction, preserving each existing order. Update the version of every affected list. `rank-categories` accepts an exact permutation of all names in the effective catalog plus its expected revision. Lock and verify that revision in the transaction, refuse unknown, duplicate or omitted names, and create the first project override from the wildcard view inside the same transaction. Unknown or missing item categories emit `category_rank = len(effective_list)` and increment the uncategorized count.

CATEGORY-RANK-CORE owns the `category_landing` producer and durable PostgreSQL rows. In the authoritative native landing transaction, persist the full Keeper key in `item`, the receipt's UTC epoch seconds in `landed_at`, and the category slug or explicit null effective at that landing in `category_at_merge`. Key the records by `(item, landed_at)`. Use the timestamp from the same accepted landing evidence as `rust/plangraph-cli/src/throughput/database.rs:317`; close or ingest time is insufficient. If settlement runs later, require category evidence bound to the landing and leave absent evidence as an absent row. Do not reconstruct history from the current category. An identical receipt replay is idempotent. A conflicting receipt for the same key is refused without overwriting the recorded classification.

Versioned snapshots expose `category`, `category_rank`, `effective_priority`, `priority_via`, catalog revision, ordered categories and count. Old snapshots without category metadata retain their legacy sort.

## Call paths

Port the authenticated category define, edit, import, ready, snapshot and catalog verbs at the verified native Keeper transaction. Bind the public catalog add, reorder, item set and catalog report routes and their source-symbol exports in the activation card. Refuse a category-enabled projection whose revision does not match the pinned catalog and preserve the prior published snapshot. Emit a named invalid-projection error. Current reads are `src/plangraph/keeper/store_read.py::ready_data` and `src/plangraph/keeper/store_read.py::snapshot`. Current mutation anchors include `src/plangraph/keeper/store_create.py::create_items` and `src/plangraph/keeper/store_create.py::import_items`. Sort ready rows before limiting by category rank, effective priority descending, age ascending, unblocks descending, estimate ascending and key. Keep feeder’s live-PR and CI classes first. Carry the same ordering facts through feeder DTO, grouping and launch. Extend `rust/plangraph-cli/src/feeder/selection.rs::decode_task` to read emitted unblocks/estimate, including explicit missing placement shared with Keeper; verify defaults on old snapshots. Document and exercise category joins in batch construction as well as ordinary picks.

- E1. Verify the prerequisite and amend the implementation packet before releasing the claim hold.
- E2. Record merge-time category evidence through the native settlement transaction and read it through the authenticated Keeper snapshot projection.

The pinned close client calls Keeper at `rust/plangraph-cli/src/merge_close.rs:107`; the current close transaction is `src/plangraph/keeper/store_close.py::close_merged_auto`. Bind the eventual native landing writer and snapshot reader to the single producer in `rust/plangraph-cli/src/keeper_policy/category/landing.rs`, registered by the category module. Add storage in the same native migration registry as the catalog. Publish the `category_landing` rows from that storage in the versioned snapshot for the observer's seven-day receipt window. Keep the wire fields in the Keeper contract. The activation amendment must name both deployed callers and verify that the landed-item ledger and the producer use the same receipt time before enabling the observer.

## Reuse

Use inherited priority and ready eligibility, the existing feeder class and decode path, and PostgreSQL upgrade fixtures that retain landing-stage history across migration. CATEGORY-WEB-TABLE, CATEGORY-WEB-SAVE and CATEGORY-BACKFILL-LIVE depend on this single published category contract.

The known Rust scope in the card reserves `keeper_policy/category/ready.rs`, the `plangraph keeper-policy rank-ready` entry, the category landing producer, and the `item_categories` integration target for this slice. The authenticated ready JSON and text doors must call that same projection, with full-graph unblocks emitted by its authoritative source. Land the IMPROVE-INVESTIGATION-RECORD registry prerequisite and verify its migration mapping before extending it. The activated migration registry and service/deployment caller must be verified and named before claim. Preserve the producer and test paths for FEEDER-ORDER-USES-PLAN-WAVE-AND-UNBLOCKS-COUNT, which extends them after this slice lands. Existing docs guides receive in-place pointers without growing. This card creates the canonical ready-module and integration-test mappings consumed downstream.

## Tests

The activation amendment binds these named Rust cases to the actual native service and its integration tests. Require exact selectors and named passing results on the implementation head.

- X1. E2, changed. cargo target item_categories::category_landing_preserves_merge_time_provenance. Asserts B2's outcome. `rust/plangraph-cli/tests/item_categories.rs` (new test, new file).

- `catalog_add_reorder_and_read_respect_project_scope_and_revision` drives the real authenticated commands or API. Add a default category after creating an override, reorder with the current revision, and read both catalogs. Assert cross-project authorization, duplicate, omission, unknown category and stale revision refusals without partial writes.
- `category_edit_and_concurrent_apply_preserve_human_changes` sets an item category through the ordinary edit, checks audit provenance and verifies an unauthorized edit is refused. With CATEGORY-BACKFILL-LIVE, bind the sampled decision to the same item and prove a concurrent human edit defeats the stale apply without losing data.
- `category_ready_snapshot_and_feeder_share_rank` drives rank and priority changes, checks legacy inputs and rejects revision mismatch while retaining the prior publication.
- `postgres_category_upgrade_preserves_landing_history` migrates the PostgreSQL fixture twice and validates landing history, seeds and catalog revisions.

## Non-goals

Keep browser writes, backfill, telemetry and reserved shares in their own items.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Keep the implementation unclaimable until the verified owner paths and closure checks are bound in the card and tree. | judged: prerequisite path missing or authority pending / prerequisite landed and this card amended / owner route and affected tests in the amended packet |
| B2 | E2 | Settle real PostgreSQL fixtures for a categorized item, a known uncategorized item and an item without landing-time category proof. The snapshot matches the ledger timestamps, distinguishes explicit null from absence, preserves history after a later category edit, and remains unchanged on identical replay or conflicting receipt refusal. | X1 |

Run the card check from the checkout root.

```sh
if true; then printf '%s\n' 'UNCLAIMABLE - native PostgreSQL migration, Keeper transaction and snapshot projection required' >&2; exit 1; fi
```
The failing readiness command is intentional. The activation amendment confirms or updates the reserved paths against the landed native service and binds the production tests and callers. Restore coverage for ready/feeder/snapshot tie parity, wildcard add after an override, stale/duplicate/missing permission-safe reorder attempts, PostgreSQL upgrade retaining landing-stage rows, and legacy category-free snapshots. Require the exact X1 passing result from the settlement and snapshot integration before enabling the experiment.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. Which Rust service owns the PostgreSQL migration, import, landing transaction and published projection? Options are bind an existing deployed native transaction once verified, or schedule a prerequisite port. Default is hold until the owner and exact deployment, source and test paths are named.
