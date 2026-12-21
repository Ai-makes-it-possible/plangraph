# CATEGORY-RANK-CORE

- plan_source. Supplied keeper digest for `plangraph:CATEGORY-RANK-CORE` in batch sb19-1102. SHA-256 of the reviewed input 4434ec6833627005bf264f461fbebbcaa06ba8c1a5897e36d666a9bf64d655a8
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 9504d7eec60f00372e4119ac9dd7766874ebd2a6905fb52c99cdda95658aa9e4
- tree SHA-256. 032dfcc6cbdd7582d9f07d3122e11b2926460b0c25360c8454d95eef7fd1ef9a
- evidence_after_deploy. Record PostgreSQL migration and history-preservation results, followed by a deployed category reorder reflected in ready, snapshot and feeder.

## Objective

Persist per-project category ordering in Keeper and expose one rank projection to ready, snapshot and feeder consumers.

## Decision sources

**Claim status: UNCLAIMABLE.** Native PostgreSQL migration, Keeper transaction and snapshot projection required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

D-6826 slices ITEM-CATEGORY-RANKED. The supplied slice specifies wildcard default rows, one Keeper-computed numeric ordinal, and the ready tie-break including unblocks and estimate. Those explicit slice requirements supersede the umbrella’s nullable tail rank and simpler comparator. Keep the umbrella catalog revision as a separate wire field. The canonical default seed order is speed, efficiency-tokens, efficiency-quality, bug-fix, reliability, telemetry, security, network, planning, ui-ux, feature, cleanup. This supersedes the nine-name list in ITEM-CATEGORY-RANKED and governs backfill and web table consumers. Preserve PRIORITY-INHERIT-EFFECTIVE’s numeric projection. D-7209 retired SQLite copy (`docs/KEEPER.md:82`); validate the PostgreSQL upgrade and backup path.

## State and ownership

Keeper owns a nullable item category, `categories(project, name, rank)` with name and rank unique per catalog, and a separate `category_catalog_versions(project, revision)` row for each materialized list. Use a DB sequence for monotonic revisions. Effective lists without an override read `*` and its revision. `add-category` appends to `*` and every materialized project list in one transaction, preserving each existing order. Update the version of every affected list. `rank-categories` accepts an exact permutation of all names in the effective catalog plus its expected revision. Lock and verify that revision in the transaction, refuse unknown, duplicate or omitted names, and create the first project override from the wildcard view inside the same transaction. Unknown or missing item categories emit `category_rank = len(effective_list)` and increment the uncategorized count. Versioned snapshots expose `category`, `category_rank`, `effective_priority`, `priority_via`, catalog revision, ordered categories and count. Old snapshots without category metadata retain their legacy sort.

## Call paths

Port the authenticated category define, edit, import, ready, snapshot and catalog verbs at the verified native Keeper transaction. Current reads are `src/plangraph/keeper/store_read.py::ready_data` and `src/plangraph/keeper/store_read.py::snapshot`. Current mutation anchors include `src/plangraph/keeper/store_create.py::create_items` and `src/plangraph/keeper/store_create.py::import_items`. Sort ready rows before limiting by category rank, effective priority descending, age ascending, unblocks descending, estimate ascending and key. Keep feeder’s live-PR and CI classes first. Carry the same ordering facts through feeder DTO, grouping and launch. Extend `rust/plangraph-cli/src/feeder/selection.rs::decode_task` to read emitted unblocks/estimate, including explicit missing placement shared with Keeper; verify defaults on old snapshots. Document and exercise category joins in batch construction as well as ordinary picks.

- E1. Verify the prerequisite and amend the implementation packet before releasing the claim hold.

## Reuse

Use inherited priority and ready eligibility, the existing feeder class and decode path, and PostgreSQL upgrade fixtures that retain landing-stage history across migration. CATEGORY-WEB-TABLE, CATEGORY-WEB-SAVE and CATEGORY-BACKFILL-LIVE depend on this single published category contract.

## Tests

Executable closure tests will be bound in the activation amendment after the prerequisites land.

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
The failing readiness command is intentional. The activation amendment replaces this packet's scope and check with the verified implementation and production tests. Restore coverage for ready/feeder/snapshot tie parity, wildcard add after an override, stale/duplicate/missing permission-safe reorder attempts, PostgreSQL upgrade retaining landing-stage rows, and legacy category-free snapshots.

## Open questions

- Q1. Which Rust service owns the PostgreSQL migration, import and published projection? Options are bind the umbrella’s verified native transaction or schedule a separate prerequisite port. Default is hold until the owner and exact deployment, source and test paths are named.
