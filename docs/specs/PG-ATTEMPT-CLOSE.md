# PG-ATTEMPT-CLOSE

- plan_source. keeper item plangraph:PG-ATTEMPT-CLOSE (D-5174, amendment of 2026-11-19, D-6329). Source digest SHA-256 01a67615cbade652d4d68ac9a2f31d4c6918798ff5ea5a21ceb4801670a24ba4 (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. c9a565784dadebd13cdd2b3f6e56214d9426c0327055a199f2ce87e4dd7dcac1
- tree SHA-256. beafa4c5e4f77a28314ad31a8a960939756f4005cec671a548b9ad90c6191d9c
- evidence_after_deploy. On the keeper host run `plangraph keeper outcome --since 30d --json --repo plangraph=<checkout>` with a router token and record the groups, the coverage counts and `missing_sources`.

## Dispatch prerequisites

- Held at dispatch false

## Objective

One command joins every spawn attempt to how its item ended and reports first-pass rate, rounds and cost per served model, effort and class.

## Decision sources

- What stands: one keeper row per terminal run with leg, served model, effort, class, exit class, tokens and cost (`rust/pg-spawnd/src/attempt_outcome.rs::project`). A run without a launched leg, a time-out included, records the fallback leg there, so the amendment's "timed-out run records its leg" is built.
- Not built: every close-time field and the report.
- Decided: the close-time fields are computed when read, from attempt rows, keeper events, item evidence and Git. The keeper's attempt table is written only by frozen Python (D-7207), and all these inputs are durable.
- Decided: a field without a producer at the base is `null` and named in `missing_sources`: `hand_edit`, `conforms`, `deviation_codes` (their producer `PLAN-CONFORMS-GATE` depends on this item), `escalation_layer`, `author_class`. No value is guessed.

Open point (owner): the item says every attempt row "gets" the fields at close. Options: (a) compute them when read, as above; (b) store them in a new Rust-owned table, which needs a keeper schema migration with operator GO and backup, and would also let `SpawnRefused` and `ContextError` be kept apart. Default: (a). Under (a) both keep the stored `exit_class` `contract_defect` and are not split.

## State and ownership

```text
plangraph keeper outcome --since 30d [--json] [--rows] [--repo PROJECT=PATH]...
```

Inputs: `GET v1/attempts?since=` (spawn rows), `GET v1/events` pages from 0 (500 each), `GET v1/show` once per item key, and `git diff --numstat` in the named checkout. The token must see all events (router).

One row per attempt:

| Field | Rule |
| --- | --- |
| `attempt_id`, `key`, `role`, `served_model`, `effort`, `class` (`task_class`), `exit_class`, `wall_s`, `cost` | the stored row; `cost` null stays null |
| `tokens` | in plus out; null when both are null |
| `review_rounds` | number of `submitted` events of the key |
| `blocker_findings`, `finding_sigs` | the HIGH, MED, P1, P2 lines (`pg_worker_core::review_text::finding_head`) of the key's `changes_requested` reasons; a signature is the first 16 hex of SHA-256 of the lowercased, whitespace-collapsed text without `:line` numbers |
| `check_pass` | false for `check_fail`; true with verified `commit+ci` evidence; else null |
| `acceptance_kind` | `review_passed`, `closed_on_decision` or `answered`, the key's last closing event |
| `pr`, `reviewed_head`, `ci_run`, `merge_sha` | from verified evidence refs and the `head` of `review_verdict` events; null when absent |
| `loc_added`, `loc_deleted`, `test_loc_added` | numstat of `merge_sha^1..merge_sha`; test files are paths with a `tests` directory or a `_tests.rs` or `_test.rs` name; null without `--repo` |
| `fallback_of` | the previous attempt of the same key and role, on another leg, that ended `usage_limit`, `outage`, `timeout`, `stall` or `worker_crash` |
| `escalated_to`, `escalation_reason` | when this attempt ended `check_fail` or `no_change`, or changes were requested before the next, and the next attempt of key and role uses another leg: that leg and the trigger |

Report: groups by (`served_model`, `effort`, `class`) and by `author_class` (`unknown` for now): `n`, `first_pass_rate` with its numerator and denominator, mean `review_rounds`, `cost` with `cost_known_n`. The denominator holds, per key, its first `implement` attempt that did not end `usage_limit` or `outage`, once the item is done or has changes requested; it passed when the item is done, the attempt ended `ok` and no `changes_requested` exists. `--rows` adds the rows to the JSON.

## Call paths

- E1. `rust/plangraph-cli/src/main.rs` handles `keeper outcome` before `keeper` arguments go to the Python CLI. New module `keeper_outcome.rs`: `run(env, args)`, and the pure `report(attempts, events, items, numstat)`. The HTTP reads use `keeper_events::Client`.

## Reuse

`keeper_events::Client` (get and events), `finding_head`, the attempt row shape of `route_shadow/input.rs`.

## Tests

In `rust/plangraph-cli/src/keeper_outcome_tests.rs` with recorded JSON and a temporary Git repository.

- X1. E1, changed. cargo target plangraph-cli::keeper_outcome::tests::one_spawn_joins_to_its_outcome. Asserts B1's row: every field of one attempt whose item was sent back once and then landed, with its merge line counts. Fails on the base.
- X2. E1, changed. cargo target plangraph-cli::keeper_outcome::tests::provider_exits_leave_the_pass_rate_denominator. Asserts B2's groups: a `usage_limit` run does not lower the rate; rounds and cost per group match hand counts. Fails on the base.
- X3. E1, changed. cargo target plangraph-cli::keeper_outcome::tests::a_field_without_a_source_is_null_and_named. Asserts B3's nulls: the five unsourced fields, a null cost and no `--repo`. Fails on the base.

## Non-goals

No change of the keeper, of the attempt projection or of routing. No dashboard: `PIPELINE-BASELINE-S2-ATTEMPT-VIEWS` owns views.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | One attempt shows its item's rounds, findings, acceptance, merge and line counts. | X1 |
| B2 | E1 | The report groups rate, rounds and cost, provider exits outside the rate. | X2 |
| B3 | E1 | An unmeasured field is null and listed, never zero. | X3 |

`docs/keeper-operations.md` gets the command and the field rules. The card's `check_cmd` passes.
