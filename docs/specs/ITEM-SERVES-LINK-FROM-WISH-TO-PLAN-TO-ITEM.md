# ITEM-SERVES-LINK-FROM-WISH-TO-PLAN-TO-ITEM

- plan_source. SHA-256 f30576dfbf3c4af8bbfb81fc547fcaba304b1333f9cd59dd7a92939b905caf83 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 5e632669a2c277c966270b6b0d400ce84d7a00ab22616f4eb40a2bef0bd7a082
- tree SHA-256. a659db3d1d5d88afde94655ac38f699e2f1b626ce65d943de1aa4acb93b80628
- evidence_after_deploy. On the landed A revision read one item via its plan and another directly, then generate a brief and context and compare the copied wish wording byte for byte.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Persist and resolve an item's main wish through its plan and carry the owner's wording unchanged through briefs and context.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. Keeper resolves item to plan to wish while forming the brief and context.

Takes in. Typed links and the wish definition.

Gives. An inherited priority and exact owner wording.

Replaces. Hand-copied intent in briefs.

## Decision sources

Source summary. Pipeline-plan-1307 O25 and December 26 slices A and B. Slice A establishes the typed relationship and copies the owner's intent.

Store one optional typed `serves` target per item for migration. Use canonical Keeper keys. A work item targets a wish directly or a plan with a wish, and a plan targets a wish. Validate absent targets, self/cycles, target kinds and read/write scope against the final transactional graph, with typed reasons. Resolve direct wish or one plan hop and inherit the wish's priority at read and ready projection unless the item has an explicit override and reason. Keep the edge out of dependencies, cycle checks for dependencies and wave construction. A wish closes only on its own verified check or an authorized owner decision.

## State and ownership

Store the edge and priority override reason in Keeper with normal batch sequencing, audit, dry run and rollback. Add Rust-owned schema migration and read projection alongside the existing Store adapter. Preserve old items without `serves` during A. A plan edit changes inherited projections immediately. Capture the owner's wish wording from its canonical definition at brief/context render time. Copy it byte for byte. Build `Serves` and `Chain` from the resolved link, and carry `Takes in`, `Gives` and `Replaces` from the item contract. Validate agreement when these fields are present.

## Call paths

- E1. Extend `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/batch_graph.rs::apply` and its graph/read adapters for create, edit, batch and rollback. Surface the typed fields in the Keeper snapshot/read views. Use `python/part_reconcile.rs::context` and `feeder/mod.rs::brief` for the packet. Wire wish closure validation into `python/keeper_rules.rs` and the shared close boundary. Feeder changes overlap PR #1809 at `brief`.

## Reuse

Extend graph authority already used by `src/plangraph/keeper/store_ops.py::_final_validation` through the native Rust adapter. `docs/specs/ITEMS-STAND-IN-LOGICAL-GROUPS.md` concerns phase placement. Preserve existing grouping and dependency semantics.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/plangraph-cli/tests/keeper_serves.rs` maps to `docs/keeper-operations.md`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_serves::serves_edges_round_trip_and_stay_out_of_ready_reachability. Asserts B1's create/edit/batch, cross-project rights, unknown or circular target refusal, inherited priority and constraint-free graph traversal.
- X2. E1, changed. cargo target plangraph-cli::keeper_serves::wish_closure_and_generated_briefs_preserve_owner_intent. Asserts B1's independent wish closure, byte-identical wording in both views, and mismatched O25 chain rejected.

## Non-goals

Propose `ITEM-SERVES-PAGE-AND-CREATE-GATE` after A. It renders wish plans/items and completion share, displays the owner's wording on items, updates all program creators including incidents, and requires the link per project after its open-item backfill. `ITEMS-WITHOUT-A-WISH-ARE-SORTED` backfills plangraph. B verifies the actual page and refusal with the eligible wish list.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Persist and resolve an item's main wish through its plan and carry the owner's wording unchanged through briefs and context. | X1 X2 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
