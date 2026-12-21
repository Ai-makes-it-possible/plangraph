# CATEGORY-RANK-CORE

- plan_source. Supplied keeper digest for `plangraph:CATEGORY-RANK-CORE` in batch sb19-1102. SHA-256 of the reviewed input 4434ec6833627005bf264f461fbebbcaa06ba8c1a5897e36d666a9bf64d655a8
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. cc175a94ffa8027c7e98e0fd6b69a0513e745a24c9898f51cd57c5269a467480
- tree SHA-256. bbc1fc2aaa46c4dd95edc2300f2fdb648fb8f32ad4037a46a3398d0bd743a61c
- evidence_after_deploy. Record PostgreSQL migration and history-preservation results, followed by a deployed category reorder reflected in ready, snapshot and feeder.

## Objective

Persist per-project category ordering in Keeper and expose one rank projection to ready, snapshot and feeder consumers.

## Decision sources

**Claim status: UNCLAIMABLE.** Native PostgreSQL migration, Keeper transaction and snapshot projection required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

D-6826 delegates the sole catalog, migration, authenticated mutation, ready projection and feeder comparator implementation to CATEGORY-RANK-CORE. ITEM-CATEGORY-RANKED consumes these interfaces and owns no catalog writes. The supplied slice specifies wildcard default rows, one Keeper-computed numeric ordinal, and the ready tie-break including unblocks and estimate. Those explicit slice requirements supersede the umbrella’s nullable tail rank and simpler comparator. Keep the umbrella catalog revision as a separate wire field. The canonical default seed order is speed, efficiency-tokens, efficiency-quality, bug-fix, reliability, telemetry, security, network, planning, ui-ux, feature, cleanup. This supersedes the nine-name list in ITEM-CATEGORY-RANKED and governs backfill and web table consumers. Preserve PRIORITY-INHERIT-EFFECTIVE’s numeric projection. D-7209 retired SQLite copy (`docs/KEEPER.md:82`); validate the PostgreSQL upgrade and backup path.

## State and ownership

Keeper owns a nullable item category, `categories(project, name, rank)` with name and rank unique per catalog, and a separate `category_catalog_versions(project, revision)` row for each materialized list. Use a DB sequence for monotonic revisions. Effective lists without an override read `*` and its revision. `add-category` appends to `*` and every materialized project list in one transaction, preserving each existing order. Update the version of every affected list. `rank-categories` accepts an exact permutation of all names in the effective catalog plus its expected revision. Lock and verify that revision in the transaction, refuse unknown, duplicate or omitted names, and create the first project override from the wildcard view inside the same transaction. Unknown or missing item categories emit `category_rank = len(effective_list)` and increment the uncategorized count. When the native settlement path supplies an immutable landing receipt, project its canonical `category_landing` row with full item key in `item`, UTC epoch-second `landed_at` matching the existing landed-item ledger, and the category slug or explicit null in `category_at_merge`. Preserve the classification effective at landing and never reconstruct old rows from the current category. Absent historical proof stays absent. The observer owns aggregation and uses this projection only after the activation amendment verifies its native writer, receipt identity and deployed read path.

Versioned snapshots expose `category`, `category_rank`, `effective_priority`, `priority_via`, catalog revision, ordered categories and count. Old snapshots without category metadata retain their legacy sort.

## Call paths

Port the authenticated category define, edit, import, ready, snapshot and catalog verbs at the verified native Keeper transaction. Bind the public catalog add, reorder, item set and catalog report routes and their source-symbol exports in the activation card. Refuse a category-enabled projection whose revision does not match the pinned catalog and preserve the prior published snapshot. Emit a named invalid-projection error. Current reads are `src/plangraph/keeper/store_read.py::ready_data` and `src/plangraph/keeper/store_read.py::snapshot`. Current mutation anchors include `src/plangraph/keeper/store_create.py::create_items` and `src/plangraph/keeper/store_create.py::import_items`. Sort ready rows before limiting by category rank, effective priority descending, age ascending, unblocks descending, estimate ascending and key. Keep feeder’s live-PR and CI classes first. Carry the same ordering facts through feeder DTO, grouping and launch. Extend `rust/plangraph-cli/src/feeder/selection.rs::decode_task` to read emitted unblocks/estimate, including explicit missing placement shared with Keeper; verify defaults on old snapshots. Document and exercise category joins in batch construction as well as ordinary picks.

- E1. Verify the prerequisite and amend the implementation packet before releasing the claim hold.

## Reuse

Use inherited priority and ready eligibility, the existing feeder class and decode path, and PostgreSQL upgrade fixtures that retain landing-stage history across migration. CATEGORY-WEB-TABLE, CATEGORY-WEB-SAVE and CATEGORY-BACKFILL-LIVE depend on this single published category contract.

The known Rust scope in the card reserves `keeper_policy/category/ready.rs`, the `plangraph keeper-policy rank-ready` entry, and the `item_categories` integration target for this slice. The authenticated ready JSON and text doors must call that same projection, with full-graph unblocks emitted by its authoritative source. Land the IMPROVE-INVESTIGATION-RECORD registry prerequisite and verify its migration mapping before extending it. The activated migration registry and service/deployment caller must be verified and named before claim. Preserve the producer and test paths for FEEDER-ORDER-USES-PLAN-WAVE-AND-UNBLOCKS-COUNT, which extends them after this slice lands. Existing docs guides receive in-place pointers without growing. This card creates the canonical ready-module and integration-test mappings consumed downstream.

## Tests

The activation amendment binds these named Rust cases to the actual native service and its integration tests. Require exact selectors and named passing results on the implementation head.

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

Run the card check from the checkout root.

```sh
if true; then printf '%s\n' 'UNCLAIMABLE - native PostgreSQL migration, Keeper transaction and snapshot projection required' >&2; exit 1; fi
```
The failing readiness command is intentional. The activation amendment confirms or updates the reserved paths against the landed native service and binds the production tests and callers. Restore coverage for ready/feeder/snapshot tie parity, wildcard add after an override, stale/duplicate/missing permission-safe reorder attempts, PostgreSQL upgrade retaining landing-stage rows, and legacy category-free snapshots.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. Which Rust service owns the PostgreSQL migration, import and published projection? Options are bind an existing deployed native transaction once verified, or schedule a prerequisite port. Default is hold until the owner and exact deployment, source and test paths are named.
