# CATEGORY-TELEMETRY

- plan_source. `plangraph:CATEGORY-TELEMETRY`, D-6826. SHA-256 0eeb6ba9cd3de6d498a4225ebbf999fbc294756ce4a5a5e7affca191e50580f3 (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 1c9356deec4c0c880fb35fe150f90cc0cb8c494a7383ff155951f1b7736564f8
- tree SHA-256. a2872de85056efa9e2024425906215b92942e49f91be30e64dd296ebdf52efe9
- evidence_after_deploy. The check runs on its timer on the keeper host (`plangraph oversight run --check categories.starvation` shows the counts), and `category-metrics.json` holds one entry per day and category.

## Dispatch prerequisites

- Held at dispatch true

## Objective

A new oversight check `categories.starvation` counts per category how many items are ready waiting and how many merged per day, counts the uncategorised ones, and reports a category that has ready items and no merge for 48 hours, at most once a day.

The item names Python files. Python is frozen, so the whole work is this Rust check and no Keeper change.

## Decision sources

- Decided: ready waiting is exactly the `items` group of the Keeper's ready answer (`ready?fmt=json&agent=true&all=1`). Scope-stale and superseded items and items that need reconciliation are in other groups, a reconfirmed item is back in `items`. No filter of its own.
- Decided: a category is read from a ready row with `feeder::decode_task`, so it is the same value the feeder orders by: the field `category`, else the note line `category: NAME`. Without a value it is `uncategorised`.
- Decided: merged means a Keeper item in state `done` with an evidence row of kind `commit` or `commit+ci` and `verified` not 0. It counts once, on the UTC day of its newest such row, under the category the item has now.
- Decided: a category is starved when it has a ready item and its newest merge is at least 48 hours old, or it has none on record. `uncategorised` is counted and never reported as starved.
- Decided: the dependencies on `plangraph:CATEGORY-RANK-CORE` and `plangraph:SUPERSEDES-LINK-CLAIM-GATE` are not needed. The category is read as the feeder reads it today, and the ready answer already leaves superseded items out. Both later changes reach this check through those two readers. The card stays held until the removal of both edges is recorded in the Keeper.

## State and ownership

- The Keeper is the source of both counts. The check writes no Keeper row.
- The Keeper's metric tables can be written only by its Python code. The daily rows are therefore in `~/.local/state/plangraph/oversight/category-metrics.json`: day, category, `ready_waiting`, `merged`. One entry per day and category, replaced on each run, written with `crate::atomic`.
- A run replaces the entries of today and yesterday (`merged`) and of today (`ready_waiting`). Older entries are not recalculated, so a later category change does not rewrite them. Entries older than 90 days are dropped.
- When the ready answer or the snapshot cannot be read, or the group `unknown` is not empty, the observation is blind and not complete. Nothing is written and no finding is cleared. The same applies to a state file that cannot be parsed, which is left as it is.

## Call paths

- E1. The timer of the oversight checks and `plangraph oversight run --check categories.starvation` call `categories::evaluate`. It reads both views with `ctx.probe.keeper_view`, counts, writes the daily entries and returns one urgent signal per starved category with `Remind::Full`, which sends it again once a day while it lasts. The counts are also the data of the observation.
- Row in `checks.toml`: `id = "categories.starvation"`, `signal = "a category has ready items and no merge for 48 hours"`, `algorithm = "threshold"`, `period = 3600`, `hosts = ["keeper"]`, `to = ["overseer"]`, `dedup = "categories.starvation:<host>:<subject>"`, `urgent = 2`, `clear_after = 1`. The subject is `category:NAME`.

## Reuse

- `feeder::{validate_ready, decode_task}`.
- The view reader of `oversight/checks/waiting.rs` (`ctx.probe.keeper_view`, error answers are a failure). The snapshot view is `fields=state,evidence,note&blocks=items`; `note` carries the category of a done item.
- The existing finding delivery, deduplication and reminder.

## Non-goals

- A category catalog, ranking or ordering (CATEGORY-RANK-CORE).
- Category history at merge time, which CATEGORY-RANK-CORE owns.
- Changing the ready classification or any Python file.

## Tests

In `rust/plangraph-cli/src/oversight/checks/categories_tests.rs`, with the fake probe and stored Keeper answers. All fail today, because the module does not exist.

- X1. E1, changed. cargo target plangraph-cli::oversight::checks::categories_tests::only_claimable_items_are_ready_waiting. Asserts B1's counts: a scope-stale row in `needs_reconcile` is not counted, a reconfirmed one in `items` is, a row without category is `uncategorised`.
- X2. E1, changed. cargo target plangraph-cli::oversight::checks::categories_tests::starved_only_with_ready_items_and_no_merge_for_48_hours. Asserts B2's finding at 48 hours and none at 47, none for a category without ready items and none for `uncategorised`; the starved category's last merged item has its category only in its note.
- X3. E1, changed. cargo target plangraph-cli::oversight::checks::categories_tests::two_runs_in_one_day_leave_one_entry. Asserts B3's single entry with the second run's values and an unchanged entry of three days ago; one merged item has its category only in its note and is counted under it.
- X4. E1, changed. cargo target plangraph-cli::oversight::checks::categories_tests::an_unreadable_view_writes_nothing. Asserts B4's blind result for both views and for a non-empty `unknown` group, with the state file unchanged.

## Acceptance

Command for X1 to X4: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib -- oversight::`. It holds X1 to X4 and the existing test `checks_toml_matches_registry`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Only claimable items count as ready waiting, uncategorised ones are counted as such. | X1 |
| B2 | E1 | A starved category is reported only while it has a ready item. | X2 |
| B3 | E1 | Two runs on one day leave one entry per day and category. | X3 |
| B4 | E1 | An unreadable source writes nothing and clears nothing. | X4 |
| B5 | E1 | The check runs live and shows the counts. | judged: needs the live Keeper / the output names each category with its ready and merged counts and the changelog fragment names the deploy step / `plangraph oversight run --check categories.starvation` |
