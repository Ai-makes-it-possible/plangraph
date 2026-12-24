# ITEMS-STAND-IN-LOGICAL-GROUPS

- plan_source. keeper item plangraph:ITEMS-STAND-IN-LOGICAL-GROUPS. Source digest SHA-256 6e891d18506f89b9e40df6597b5a7a9b97a5732613211d1fc2ca73ab84e0f67d (of the item's block in the writer brief).
- base commit. 91f6ece84f1b16457aff367514f3404ef5641f70
- card SHA-256. cdf428f22119170c49614ff354796f3705adf0ba1029e38572bd0e9b06580213
- tree SHA-256. d945266515020b53c92e43a720b49a74f1cfccf8461343803a3a2388f330608d
- evidence_after_deploy. On the served release, `plangraph phases count --site <release folder>` exits 0: no unsorted open item in any visible project and under 2 percent of finished ones. Screenshots of each project before and after are kept outside the repository.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Every item stands in a logical group of the plan page, a new item cannot be created outside one, and a count that stays above zero for a day raises an alarm.

## Decision sources

At the base: `ui/src/model/tree.ts::placeOf` places an item by `itemPhases` of `groups.json`, else by its `track`, and puts a phase that no entry names into "Not sorted yet". `groups.json` is a private file named by `PLANGRAPH_WEB_GROUPS`. The Keeper accepts any or no `track` (`store_create.py::_normalise_create`). Its frozen Python Store is extended by Rust hooks installed in `keeper_policy/refresh_preview/python/daemon.rs`. `oversight/checks/run_failures.rs` and `slices.rs` create items without a `track`.

Decided:

1. **The phase of an item is its `track`.** The known phases of a project are the phases that `groups.json` gives a group for it, and their `same_as` names.
2. **Refusal.** A new Rust hook `create_gate` wraps `Store._normalise_create` and `Store._edit`, installed after the spec hooks. It refuses a create without a `track` or with an unknown one, and an edit that removes it or sets an unknown one: code `phase_unknown`, the message lists the known phases of the project (at most 50, then the number left out). The dry run `keeper define --check` refuses the same. It does not apply to imports, to a project for which the file lists no phase, or while the Keeper configuration has no `groups_file`; a configured file that cannot be read refuses nothing and is logged once. ITEMS-STAND-IN-THEIR-PROJECT adds its rule to this hook.
3. **The two automatic creators** copy the `track` of the goal or parent item they file under.
4. **One placement rule in Rust** (`phases.rs`), the same as `placeOf`; `ui/tests/support/placement.json` holds cases that a TypeScript test and a Rust test both read. An item is unsorted when it is not cancelled and its place is the group `other`.
5. **Sorting.** `plangraph phases sort --groups FILE --plan FILE [--write]` proposes a phase for each unsorted item: (a) from `depends_on`: the phase items (`id` equal to a known phase) that reach it; one gives confidence `high`, several the nearest, `medium`; (b) else from its `track`: equal ignoring case to a phase, alias or phase title, `high`; (c) else from text: the phase whose name and title share the most words with the item's title, `low`; no shared word leaves it unsorted and listed. `--write` first copies the file beside itself with the time in the name, then writes `items` entries with `phase` and `confidence` and removes `not-sorted-yet` from them. Without `--write` it prints only.
6. **Counting.** `plangraph phases count --site DIR` (or `--plan FILE --groups FILE`) prints open and finished unsorted items per visible project and exits 1 unless open is 0 and finished is under 2 percent everywhere.
7. **The page.** Every group and phase shows done, in work (claimed or in review), waiting (open with an unfinished dependency or waiting for the owner) and missing (the other open items). Each project has one line "Not sorted yet: N" that opens that list.
8. **The hourly check** `items.unsorted` (hosts keeper, to overseer, urgent 1) counts per project with the items of the Keeper and the file of `PLANGRAPH_WEB_GROUPS`; a count above 0 without a break for 24 hours is one alarm per project.

## State and ownership

The operator owns `groups.json`; only `sort --write` changes it, with a backup. The Keeper owns items and reads the file at each create. The oversight runner keeps since when a project's count has been above 0, as `feeder.notice` keeps its time.

## Call paths

- E1. A create or edit through the Keeper (also the dry run).
- E2. `plangraph phases sort|count`.
- E3. The oversight runner's `items.unsorted`.
- E4. The project page.

## Reuse

The hook pattern of `spec_prerequisites.rs` and the typed refusal of `delivery.rs`; `model/counts.ts`; `oversight/checks/feeder_notice.rs` for the day-long condition.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::create_gate::tests::a_create_without_a_known_phase_is_refused_with_the_list. Asserts B1's refusal, list, edit and dry run.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::create_gate::tests::a_project_without_phases_or_a_missing_file_refuses_nothing. Asserts B1's limits.
- X3. E1, changed. cargo target plangraph-cli::slices::tests::a_filed_slice_takes_the_phase_of_its_parent. Asserts B1's automatic creators; the same for run failures in its module test.
- X4. E2, changed. cargo target plangraph-cli::phases::tests::the_placement_cases_of_the_page_hold. Asserts B2's shared cases.
- X5. E2, changed. cargo target plangraph-cli::phases::tests::sorting_takes_edges_then_track_then_text_and_backs_up_first. Asserts B2's sources, confidence and backup.
- X6. E2, changed. cargo target plangraph-cli::phases::tests::the_count_fails_above_the_limits. Asserts B2's exit status.
- X7. E3, changed. cargo target plangraph-cli::oversight::checks::unsorted::tests::a_day_above_zero_raises_one_alarm. Asserts B3's 23 and 25 hour cases.

Page tests, each failing today: `ui/src/model/place.test.ts` reads the shared cases; `ui/tests/sorted.spec.ts` "each group and phase shows done, in work, waiting and missing" and "the unsorted line opens the list".

## Non-goals

No private group name in the repository, no new field in the Keeper, no automatic writing of `groups.json` by a service, no moving of items between projects.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An item without a known phase is refused with the list of phases. | X1 X2 X3 |
| B2 | E2 | Unsorted items are proposed, written with a backup and counted. | X4 X5 X6 |
| B3 | E3 | A count above zero for a day raises an alarm. | X7 |
| B4 | E4 | The page shows the four counts and the unsorted line. | judged E4: the check format takes no TypeScript test / the named page tests pass / `npm --prefix ui run check` |

The card's `check_cmd` passes. Live: the operator adds `groups_file` to the Keeper configuration, runs `sort`, reads the low entries, runs `sort --write`, then `evidence_after_deploy`.
