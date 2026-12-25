# ITEMS-STAND-IN-LOGICAL-GROUPS

- plan_source. keeper item plangraph:ITEMS-STAND-IN-LOGICAL-GROUPS. Source digest SHA-256 6e891d18506f89b9e40df6597b5a7a9b97a5732613211d1fc2ca73ab84e0f67d (of the item's block in the writer brief).
- base commit. b104277d467de7baade5c1a3908a0dd94350da79
- card SHA-256. 1b9ab62471b783fca919f5b89297691f93f2e5b7e55987892591f416150f59ec
- tree SHA-256. 65afae438e8de2285cdc279b25dd874941486eaa2f7733e4e27319c107e43382
- evidence_after_deploy. On the served release, `plangraph phases count --site <release folder>` exits 0: no unsorted open item in any visible project and under 2 percent of finished ones, and `keeper define --check` refuses one definition without a `track`. Screenshots of each project before and after are kept outside the repository.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Every item stands in a logical group of the plan page, a new item cannot be created outside one, and a count that stays above zero for a day raises an alarm.

## Decision sources

At the base: `ui/src/model/tree.ts::placeOf` places an item by `itemPhases` of `groups.json`, else by its `track`, and puts a phase that no entry names into "Not sorted yet". The page already shows the four counts and the clickable "Not sorted yet: N" line (`ui/src/model/counts.ts`, `ui/src/pages/ProjectPage.tsx`, `ui/tests/sorted.spec.ts`, PR #1702). `groups.json` is a private file named by `PLANGRAPH_WEB_GROUPS`. The Keeper accepts any or no `track` (`store_create.py::_normalise_create`). Its frozen Python Store is extended by Rust hooks installed in `keeper_policy/refresh_preview/python/daemon.rs`.

Decided:

1. **The phase of an item is its `track`.** A phase of a project is known when the placement rule of point 4 puts it into a group that exists (not `other`), so a `same_as` name whose target is missing or circular, with no group of its own, is unknown. The constant `UPKEEP`, the holding phase for automatic work, is always known.
2. **Refusal.** A new Rust hook `create_gate`, installed after the spec hooks, wraps `Store._normalise_create`, `Store._edit` and `Store._insert_item`. It refuses a create without a `track` or with an unknown one, and an edit that removes it or sets an unknown one: code `phase_unknown`, the message lists the known phases (at most 50, then the number left out). The dry run `keeper define --check` refuses the same. A move between projects (`rehomed_from`) whose track is unknown at the destination gets `UPKEEP`. Imports, a project for which the file lists no phase, and a Keeper without `PLANGRAPH_WEB_GROUPS` are not checked. A set file that cannot be read or parsed refuses the create or track edit with the retryable code `placement_unavailable`.
3. **Automatic creators set a track.** `run_failures.rs` (goal and lanes), `land/docs_audit.rs` and `ci_watch/keeper.rs` (flake task, main goal, fix lanes) set `UPKEEP`. `slices.rs` copies the parent's `track`, and files with `UPKEEP` when there is none or the Keeper answers `phase_unknown`.
4. **One placement rule in Rust** (`phases.rs`), the same as `placeOf`; `ui/tests/support/placement.json` holds cases that a TypeScript test and a Rust test both read. An item is unsorted when it is not cancelled and its place is the group `other`.
5. **Sorting.** `plangraph phases sort --groups FILE --plan FILE [--write]` proposes a phase for each unsorted item: (a) from `depends_on`: the phase items (`id` equal to a known phase) that reach it; one gives confidence `high`, several the nearest, `medium`; (b) else from its `track`: equal ignoring case to a phase, alias or phase title, `high`; (c) else from text: the phase whose name and title share the most words with the item's title, `low`; no shared word leaves it unsorted and listed. `--write` holds a lock beside the file, copies the file with the time in the name, writes `items` entries with `phase` and `confidence` (removing `not-sorted-yet`) through `atomic::write_keeping_permissions`, and refuses when the file changed since it was read. Without `--write` it prints only.
6. **Counting.** `plangraph phases count --site DIR` (or `--plan FILE --groups FILE`) prints open and finished unsorted items per visible project and exits 1 unless open is 0 and finished is under 2 percent everywhere.
7. **The hourly check** `items.unsorted` (hosts keeper, to overseer, urgent 1) counts per project with the items of the Keeper and the file of `PLANGRAPH_WEB_GROUPS`. A count above 0 for 24 hours is one alarm per project. A reading of 0, or more than 2 hours without a reading, restarts the clock. No variable or an unreadable file makes the check fail as not run, never pass.

## State and ownership

The operator owns `groups.json`; only `sort --write` changes it. The Keeper service and the oversight runner read the same path from the one variable `PLANGRAPH_WEB_GROUPS`, on each use. The oversight runner keeps since when a count has been above 0 and when it last read it, as `feeder.notice` keeps its time.

## Call paths

- E1. A create or edit through the Keeper (also the dry run).
- E2. `plangraph phases sort|count`.
- E3. The oversight runner's `items.unsorted`.
- E4. An automatic creator.

## Reuse

The hook pattern of `spec_prerequisites.rs` and the typed refusal of `delivery.rs`; `atomic.rs`; `oversight/checks/feeder_notice.rs` for the day-long condition.

## Tests

The card's `check_cmd` fails when a Keeper test is skipped for want of a database.

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::create_gate::tests::a_create_without_a_known_phase_is_refused_with_the_list. Asserts B1's refusal, list, edit, dry run, the refusal of a `same_as` name with a missing and with a circular target, and the move that gets `UPKEEP`.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::create_gate::tests::an_unset_file_refuses_nothing_and_an_unreadable_one_refuses_for_a_retry. Asserts B1's limits and `placement_unavailable`.
- X3. E4, changed. cargo target plangraph-cli::slices::tests::a_refused_parent_phase_is_filed_as_upkeep. Asserts B1's creators against the refusal; the run-failure, docs-audit and CI-watch module tests assert the `UPKEEP` track of each definition.
- X4. E2, changed. cargo target plangraph-cli::phases::tests::the_placement_cases_of_the_page_hold. Asserts B2's shared cases.
- X5. E2, changed. cargo target plangraph-cli::phases::tests::sorting_takes_edges_then_track_then_text_and_publishes_safely. Asserts B2's sources, confidence, backup, and the refusal when the file changed after the read.
- X6. E2, changed. cargo target plangraph-cli::phases::tests::the_count_fails_above_the_limits. Asserts B2's exit status.
- X7. E3, changed. cargo target plangraph-cli::oversight::checks::unsorted::tests::a_day_above_zero_raises_one_alarm. Asserts B3's 23 and 25 hour cases, the zero reading, the gap and the unreadable file.

Page: `ui/src/model/place.test.ts` reads the shared cases; it and `ui/tests/sorted.spec.ts` keep passing (the page's behaviour exists).

## Non-goals

No private group name in the repository, no new field in the Keeper, no automatic writing of `groups.json` by a service, no moving of items between projects.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 E4 | An item without a known phase is refused with the list of phases, and automatic work is still filed. | X1 X2 X3 |
| B2 | E2 | Unsorted items are proposed, published whole with a backup and counted. | X4 X5 X6 |
| B3 | E3 | A count above zero for a day raises an alarm. | X7 |

The card's `check_cmd` passes. Live: the operator gives `UPKEEP` a group in every project of `groups.json`, runs `sort`, reads the low entries, runs `sort --write`, sets `PLANGRAPH_WEB_GROUPS` for the Keeper service and the oversight runner, then `evidence_after_deploy`.
