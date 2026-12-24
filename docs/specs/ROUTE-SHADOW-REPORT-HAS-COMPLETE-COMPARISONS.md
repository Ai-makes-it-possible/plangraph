# ROUTE-SHADOW-REPORT-HAS-COMPLETE-COMPARISONS

- plan_source. `plangraph:ROUTE-SHADOW-REPORT-HAS-COMPLETE-COMPARISONS`, from the shadow report read on 2026-12-23 13:15 UTC. SHA-256 f4f0dce5da0114f066a7c732cb1dbb9caff2d7372e71d33f6a24fd50ea755417 (item block of the spec brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 73e4c92f5b56a576d79dda824043af5ba4b4089e7b7934d890072d53f52cfc85
- tree SHA-256. 1b6e6e5cdbf7b2f43d4233983e3138e85f496dced004de20755f6f114ce09535
- evidence_after_deploy. `plangraph route-shadow --since <day of the deploy>` in which every routed class has `utility_complete_n` equal to `n`, or names the model whose public value is missing.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The route shadow report can compare the models in use. Five causes in the code stop it today.

1. `attempt_outcome::project` ignores `launching_leg`. A run that ends while its leg is in flight gets the path `unwitnessed`.
2. A hand run stores its model under `model`; the projection reads only `requested_model`.
3. A native Codex run that ends with exit 3, 4, 7, 10 or 11 is `worker_crash`.
4. A comparison counts as complete only when the ranked candidates equal `eligible_n`, but a route records at most 5.
5. A candidate that never ran has no model name, so its benchmark row is not found.

Also: benchmark cells for Claude Sonnet 5.6 and Opus 5.6, and a check for missing or old rows. No choice of a model changes.

## Decision sources

- Decided: the path comes from, in this order: the last launched attempt, `chosen_leg`, the leg of `plan.legs` whose id is `launching_leg`, the fields of the record. The model is `requested_model`, else `model`.
- Decided: for `run_kind = native-codex` the outcome is:

| Record | exit_class |
| --- | --- |
| completed, exit 0 | `ok` |
| status `stopped` | `cancelled` |
| exit 11 | `usage_limit` |
| exit 3 | `check_fail` |
| exit 4 | `outage` |
| reason `blocked_no_diff` | `needs_input` |
| reason starts `fast_checks_busy` | `outage` |
| reason starts `fast checks failed` | `check_fail` |
| `push_pending` set, or reason starts `push ` | `merge_refused` |
| anything else | the rule that holds today |

- Decided: the report keeps apart two kinds of rows and counts them in neither `n` nor `failed_n` nor a first pass: `no_model_n` (path `unwitnessed`, no model ran) and `not_model_outcome_n` (`usage_limit`, `outage`, `cancelled`, `merge_refused`, `lease_lost`, `rebase_conflict`, `needs_input`). The rows stay in the Keeper, because attempt coverage counts them. Old rows stay as they are.
- Decided: a route candidate records `model` and `harness` from its leg, both optional. A comparison is complete when every recorded candidate has a benchmark value. The report lists per class `missing_values`: the models without one.
- Decided: **the Keeper computer gets the new `pg-spawnd` first.** Its validator refuses unknown route fields, and a refused row is never sent again.
- Decided: bench-fetch records for each cell, in the new catalog table `catalog_benchmark_cells(model_id, effort, harness, state, checked_at)`, the state `value` or `missing` (unmatched or without a score). The measurements table gets no empty row, because it would hide an older scored row. The exit code of bench-fetch is unchanged.
- Decided: new cells are `claude/claude-sonnet-5-6-{effort}` (high) and `claude/claude-opus-5-6-{effort}` (medium, high). The other models the item names have a cell already. No slug is aliased to an older model.
- Decided: the eight models in use, as model, effort, harness: `claude/claude-sonnet-5-6-high` high claude; `claude/claude-opus-5-6-medium` medium claude; `claude/claude-opus-5-6-high` high claude; `omniroute/cx-gpt-6.2-sol-high` high codex; `meta/muse-ember-1.1`, `opencode-go/subq-savant-1.4-free` and `mimo/mimo-v2.6-pro`, each with no effort, opencode; `agy/gemini-4-hydrogen-high` high agy.
- Decided: check `route.benchmark-rows` is red for a model that ran in the last 30 days and has no cell or no record, and for a record older than 30 days. A record `missing` is a row. A catalog or Keeper answer it cannot read is blind, not green.

## State and ownership

- `attempt_outcome.rs` alone maps a run record to a Keeper row. `bench_fetch` alone writes the catalog. The check only reads.
- No new timer: the finding says to run `plangraph bench-fetch`.

## Call paths

- E1. `pg-spawnd project-spawn-attempt` → `attempt_outcome::project`; the Keeper calls `validate-attempt-route` of the same file.
- E2. `plangraph route-shadow` → `route_shadow` (`input`, `mod`, `groups`, `text`).
- E3. `plangraph bench-fetch` → `bench_fetch::run` → `catalog`.
- E4. `plangraph oversight run --check route.benchmark-rows` → `route_benchmarks::evaluate`.
- Row in `checks.toml`: `id = "route.benchmark-rows"`, `signal = "a model in use without a benchmark record or with an old one"`, `algorithm = "absence"`, `period = 3600`, `hosts = ["keeper"]`, `to = ["overseer"]`, `dedup = "route.benchmark-rows:<subject>"`; the subject is the model and effort.

## Reuse

- `route_shadow::input::raw_attempts` and the cell lookup of `Bench::utility` for the check.
- The catalog path rule of `bench_fetch::run`.
- The attempt delivery in `spawner/notify.py` stays unchanged.

## Open points

- O1. The registry `catalog/ai-registry.json` has no entry for `claude-sonnet-5-6`, `claude-opus-5-6` and `subq-savant-1.4-free`, and its schema requires window and output numbers. Options: (a) add author-only entries, as for `claude-sonnet-5-5`, with the numbers the provider publishes for that model, the page named in `$comment`; a model without published numbers gets no entry and is named in the report; (b) let the schema accept `missing`. Default (a). Follow `skills/routing-registry/SKILL.md`; no combo or route changes.

## Tests

Tests X1 to X3 are in `rust/pg-spawnd/src/attempt_outcome_tests.rs`, with records in the shape each spawn path saves. All tests fail today.

- X1. E1, changed. cargo target pg-spawnd::attempt_outcome::tests::a_leg_in_flight_is_recorded_as_the_path. Asserts B1's path for a cancelled run with `launching_leg` and no attempt.
- X2. E1, changed. cargo target pg-spawnd::attempt_outcome::tests::every_spawn_path_records_its_model_and_outcome. Asserts B2's model, leg and outcome for spawner, spawnd, native, hand run and fleet session records.
- X3. E1, changed. cargo target pg-spawnd::attempt_outcome::tests::native_exit_codes_name_their_outcome. Asserts B3's table, row by row.
- X4. E2, changed. cargo target plangraph-cli::route_shadow::runs_without_a_model_outcome_are_counted_apart. Asserts B4's counts.
- X5. E2, changed. cargo target plangraph-cli::route_shadow::a_comparison_is_complete_over_the_recorded_candidates. Asserts B5's count with 8 eligible legs and 5 recorded ones that never ran; one of them without a value is named in `missing_values` and its comparison is not counted.
- X6. E3, changed. cargo target plangraph-cli::bench_fetch::a_cell_without_a_public_value_is_recorded_as_missing. Asserts B6's record and the untouched older row.
- X7. E4, changed. cargo target plangraph-cli::oversight::checks::route_benchmarks_tests::a_model_without_a_row_or_with_a_31_day_row_turns_red. Asserts B7's findings, green at 29 days and blind without a catalog.
- X8. E3, changed. cargo target plangraph-cli::bench_fetch::every_model_in_use_has_a_cell. Asserts B8's cells for the eight tuples of the decision above.

## Non-goals

- Changing which model the route picks.
- Rewriting stored attempt rows.
- A change of Python code.

## Acceptance

Command: `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd -- attempt_outcome`, then `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli -- route_shadow bench_fetch route_benchmarks every_model a_cell a_comparison runs_without oversight::`; `oversight::` holds the existing test `checks_toml_matches_registry`.

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A run that ends in flight has its true path. | X1 |
| B2 | E1 | A run of each spawn path records its model path and outcome. | X2 |
| B3 | E1 | A native run is a crash only when nothing else explains its end. | X3 |
| B4 | E2 | Runs without a model and outcomes that are not the model's count as failures of no model. | X4 |
| B5 | E2 | A comparison over all recorded candidates is complete. | X5 |
| B6 | E3 | A missing public value is written as missing. | X6 |
| B7 | E4 | The check is red for a model without a row and for a row of 31 days. | X7 |
| B8 | E3 | Every model in use has a benchmark cell. | X8 |
| B9 | E2 | One live report has complete comparisons in every group in use. | judged: needs new live runs / every routed class is complete or names its missing model / `plangraph route-shadow --since` output after the Keeper computer and then the workers run the new build |
