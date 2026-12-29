# ITEM-SERVES-LINK-FROM-WISH-TO-PLAN-TO-ITEM

- plan_source. SHA-256 f30576dfbf3c4af8bbfb81fc547fcaba304b1333f9cd59dd7a92939b905caf83 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. 1a054c0adafef786416c9e48c5dda49090648926e787f83e7add655ba8efd074
- tree SHA-256. 975f027be9c4141e18c68438e4163deeefb0100c83f9fb3b2633a421ecf10b2b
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

Store one optional typed `serves` target per item for migration. Use canonical Keeper keys. A wish is a direct dependency of `plangraph:OWNER-WISHES`, as discovered by `ui/src/model/wishes.ts`; membership takes precedence over other roles. Mark a plan explicitly with a new boolean `serves_plan` on the item definition, default false, independent of the existing kind enum. Reject marking a registered wish as a plan and require a marked plan to point directly to a wish. An ordinary item may target a wish or a marked plan with a wish. The wish membership lookup uses the post-batch graph and authority checks cover every hop and projected field. Validate absent targets, self/cycles, target kinds and read/write scope against the final transactional graph, with typed reasons. Resolve direct wish or one plan hop and inherit the wish's priority at read and ready projection unless the item has an explicit override and reason. Keep the edge out of dependencies, cycle checks for dependencies and wave construction. A wish closes only on its own verified check or an authorized owner decision.

## State and ownership

Store `serves`, `serves_plan` and `serves_priority_override_reason` in one Rust-owned definition overlay keyed by the Keeper item. Use normal batch sequencing, audit, dry run and rollback. Preserve old items without a link during A. A plan edit changes inherited projections immediately. Use the first description line prefixed `His words: `, as in `wishes.ts`, and preserve the bytes after the prefix through the projection and renderers. A wish without that line is reported with missing wording. Supply the resolution in one `serves_context` object on authorized show, context and ready rows. In `feeder/selection.rs::decode_task`, load it into `Task` for `feeder/mod.rs::brief`. Build `Serves` and `Chain` from the resolved link, and carry `Takes in`, `Gives` and `Replaces` from the item contract. Validate agreement when these fields are present.

## Call paths

- E1. Install the Rust adapter in `python/daemon.rs::run_keeper_daemon`. Extend the existing adapter in `python/deployment_graph/write.rs` for `CreateMixin._normalise_create`, `_insert_item`, `_edit` and `SupportMixin._append`. Extract typed fields before calling the legacy normalizer, so `store_create.py::_folded_note` never sees them, then add them to the normalized definition for native persistence inside `_insert_item`. Extract the typed edit fields before legacy `_EDITABLE` validation. Port the typed-only edit branch into Rust with the same manage, open-state and epoch checks, edit transaction and definition event. For mixed edits carry the native fields into the existing transactional definition event hook, applying them under the same checks. Omission preserves the current value, and explicit `serves = null` clears the link. Validate standalone create and edit under their write lock and batch changes through `batch_graph.rs::apply` and its `Store._final_validation` binding, so a batch can refer to a wish or plan created later in that batch. Include typed old/new values in the normal definition event and use the same transactional overlay for check and rollback paths.
- E1, read path. Register the next native migration in `keeper_deployment_schema.rs` and its existing runner. Extend `python/deployment/read.rs::name_fields` to register the raw fields and `serves_context` in `snapshot_filter.FIELDS` before serving, and its snapshot projector to supply them only for authorized rows. Bind Rust projection at `store_read.py::show`, `store_context.py::_task_context`, `_brief_context` and `_ready_items`, and `brief.py::build` and `brief_text` for the actual `pg show --brief` text and API responses. Use the existing Rust bindings for these Python boundaries. Apply wish closure validation to Keeper’s done transitions via the same Store adapter. Feeder changes overlap PR #1809 at `decode_task`, `Task` and `brief`.

## Reuse

Extend graph authority already used by `src/plangraph/keeper/store_ops.py::_final_validation` through the native Rust adapter. `docs/specs/ITEMS-STAND-IN-LOGICAL-GROUPS.md` concerns phase placement. Preserve existing grouping and dependency semantics.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/plangraph-cli/tests/keeper_serves.rs` maps to `docs/keeper-operations.md`.

Register the source mapping `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/serves.rs` to `docs/keeper-operations.md` in its own fragment.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_serves::serves_edges_round_trip_and_stay_out_of_ready_reachability. Asserts B1's standalone create, typed-only edit, mixed edit and batch through the real API. Check typed fields in a field-filtered snapshot and their absence from `note`, then verify rollback, cross-project rights, unknown or circular target refusal, rejected ordinary target, wish/plan membership, inherited priority and constraint-free graph traversal.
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
