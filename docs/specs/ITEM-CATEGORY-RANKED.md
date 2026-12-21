# ITEM-CATEGORY-RANKED

- plan_source. Keeper item `plangraph:ITEM-CATEGORY-RANKED`, D-6686, D-7088, rules 3.59 and 3.76. SHA-256 of the reviewed umbrella input b37385763462cecaa9e84874b9ec6a0a4f93bb1b78b641879f4cb53d959ec682
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 5f1ba6cd0b32ed4d0b96d1df8ce0f3606e45796722eb5fbc54410dfc7218c661
- tree SHA-256. 9faff760c8b049012c7f26f099bb976bbf45f8c36b0ce3b75807eefa2e126175
- evidence_after_deploy. Record activation revision, classified and uncategorized totals, seven days of per-category merge and ready counts, and any 48-hour alerts before deciding on a reserved share.

## Objective

Rank eligible Keeper items by each project's configured category order across ready, feeder and the web table.

## Decision sources

CATEGORY-RANK-CORE owns the canonical twelve-seed list, effective catalog revision and numeric uncategorized tail rank. This replaces this umbrella's historical nine-name seed and null-rank contract. Keep the current numeric priority regime in rule 3.59 (D-6375 as amended). The category experiment supplies a distinct comparator field. Keeper preserves its existing ready groups. It places indexed live PRs in `in_progress`, then ranks eligible ready rows by category, inherited effective priority descending, creation time oldest first, unblocks descending, estimate ascending and item key. Apply that order before the existing limit on the eligible `items` group. Leave ancillary groups untruncated. CI repair class precedence is feeder-only because the Keeper ready path does not receive CI repair signals. The feeder retains its existing class inference and eligibility exclusions. In `eligible`, `pick_batch` and `form_batches`, use one comparator: existing class, category rank, effective priority descending, existing age, unblocks descending, estimate ascending and key. Relatedness and size constraints still choose membership. Use the comparator for remaining candidates, each related group, each formed batch, and batch launch order by lead item. Category sorting is the web default; explicit user sort and filter settings continue to work (`src/plangraph/views.py::ready`, `rust/plangraph-cli/src/feeder/selection.rs::eligible`, `rust/plangraph-cli/src/feeder/selection.rs::effective`, `src/plangraph/web/page_table_model.js`).

## State and ownership

Keeper owns a per-project catalog and one versioned permutation of all registered category keys. Adding a unique canonical slug appends it in the same transaction. Reordering checks the previous revision and validates an exact complete permutation. Unknown, duplicate or cross-project entries fail atomically. Editing the nullable item category validates project and category under the same item and rank snapshot. Integrate category into define (including batch), definition edit and read responses before publishing. Persist event/provenance for category mutation and backfill using existing Keeper owner and audit semantics. Land IMPROVE-INVESTIGATION-RECORD first. Extend its native migration registry with the next numbered category step. The registry is an existing file at that implementation base. Seed existing projects idempotently and leave old items nullable until an authorized dry-run backfill is reviewed. Rollback of the experiment disables category precedence with the recorded policy switch and retains category data.

## Call paths

Serve catalog add, order and item category operations through the installed authenticated Keeper principal and existing project management rights. Bind the deployed native definition and edit prerequisites before changing their behavior. Scope the Rust entry points and leave the frozen Python files outside this write set. Keep `views.ready` and the closure in `ContextMixin::_ready_items` for internal eligibility, claim-train side effects and inherited priority. In the authorized ready handler use `_ready_groups(n=None)`, which calls `_ready_items(n=None)` and preserves closure side effects. Apply the native projection to those groups before returning the JSON or formatting the text result. Implement `plangraph keeper-policy rank-ready` as a JSON-in/JSON-out entry to the same Rust comparator for fixture and local callers. Its input is complete JSON rows, the project catalogs and the requested limit. Row facts are `key`, `project`, `ready_status`, `effective_priority` and `created_at`, with category fields joined by key from the native projection. It returns ranked groups with the eligible-items limit applied after sorting and preserves group membership, warnings and context. The live JSON and text ready doors call the same projection, while offline baseline views retain closure-based eligibility without category metadata until querying the authorized rank view. Snapshot, ready JSON, CLI, feeder and web use `category` (slug or null), `category_rank` (zero-based unsigned 32-bit index, with effective catalog length reserved for uncategorized versioned rows), and `category_rank_revision` (positive unsigned 64-bit project catalog revision encoded as a decimal JSON string or null). Ready/snapshot envelope `category_catalogs` maps each project to `revision` and ordered `categories` slug array. Fields are additive and optional to old clients; legacy rows with no category metadata retain the old order and a revision mismatch is a named invalid projection. Mixed-project lists compare ordinal rank before effective priority. Preserve the prior published snapshot if the category projection fails (`src/plangraph/keeper/store_create.py::create_items`, `src/plangraph/keeper/store_create.py::edit_definition`, `src/plangraph/keeper/store_read.py::ready_data`, `rust/plangraph-cli/src/feeder/selection.rs::decode_task`).

CATEGORY-WEB-TABLE owns the read-only browser panel, the `rust/item-category-web` crate, workspace registration, lockfile and page-template mount. Provide the native publisher contract through the umbrella's `render_category_page.rs` and Rust command dispatch so that the slice can integrate its locked Wasm and bindings without altering the frozen Python renderer. Verify the publisher contract first using staged asset inputs. The umbrella consumes the slice's published-page evidence after it lands. CATEGORY-WEB-SAVE alone owns any authorized reorder interaction. Keep the displayed table read-only until that operator decision is recorded.

- E1. Exercise the authenticated Keeper category projection and feeder selection.
- E2. Assemble the native page artifact using a versioned snapshot and staged component assets.
- E3. Run the existing oversight observation path against the seven-day category experiment fixture.

## Reuse

Use existing inherited priority, feeder repair classes, project auth and table state. Backfill nonterminal items with versioned key and track rules, then send only unclassified candidates to the approved inexpensive classification pass. Require sampled review and per-row source. Apply through CATEGORY-BACKFILL-LIVE's existing same-snapshot batch event fence and preserve concurrent human edits.

## Tests

Every named test below is new. The renderer’s `changed` marker applies to every test added by this implementation. The per-test annotation gives the file status.

- X1. E1, changed. cargo target item_categories::category_ready_and_feeder_rank_after_repair_before_priority. Asserts B1's outcome. `rust/plangraph-cli/tests/item_categories.rs` (new test, new file).
- X2. E2, changed. cargo target item_categories::category_publisher_embeds_bound_table_assets. Asserts B2's outcome. `rust/plangraph-cli/tests/item_categories.rs` (new test, new file).
- X3. E3, changed. cargo target item_categories::category_experiment_reports_starvation. Asserts B3's outcome. `rust/plangraph-cli/tests/item_categories.rs` (new test, new file).

## Non-goals

Reserved shares before the experiment is read, reprioritizing numeric values, inferring categories for terminal history, a new web app or a Node source change.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A catalog reorder changes ready, snapshot and feeder ordering while preserving inherited priority and feeder class precedence. | X1 |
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
run X1 category_ready_and_feeder_rank_after_repair_before_priority -p plangraph-cli --test item_categories
run X2 category_publisher_embeds_bound_table_assets -p plangraph-cli --test item_categories
run X3 category_experiment_reports_starvation -p plangraph-cli --test item_categories
'
```

For umbrella closure, record the live experiment and the CATEGORY-WEB-TABLE artifact and browser receipts. CATEGORY-WEB-SAVE supplies any separately authorized write proof.

## Review r1 muse

PATH. The native ranking port takes enriched JSON rows, preserves the closure caller, and fixes grouping and launch order in the feeder. The browser component owns the category-enabled panel and uses the existing preference format. SOURCE. Repair precedence has an explicit feeder boundary and the category wire fields are pinned. SCOPE. The native migration file is extended after its predecessor. TEST. The browser-target build and its smoke coverage belong to CATEGORY-WEB-TABLE after the publication entry is available.
