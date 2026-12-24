# FLEET-WRITER-CAP-AND-TOKEN-BUDGET-AT-THE-KEEPER-CLAIM

- plan_source. the keeper item of this specification (split from the feeder cap item by its spec review r1; rule 3.117, D-7081), narrowed by D-7363 (3). Source digest SHA-256 c0d94571090ed151f4ab2b3b0f49a48a803acdd96c157992e7da14e841a1715d (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 9e616769e0a10a04ef99ef13037f51228b4fd2a6a5ea9ef8a92080723fadbecd
- tree SHA-256. 0231fb95c92e5c720275f86a09e8603622d0fc535f0d87cccd15d25e7aed4436
- evidence_after_deploy. After the keeper restart, count claim refusals per code for 24 hours with the one query in Acceptance.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The keeper refuses a writer claim that would exceed a fleet-wide hourly token budget. The check runs inside the claim's write transaction, so two computers cannot both take the last allowance.

## Decision sources

- Decided: no fleet writer cap. The item also asked for one. D-7363 (3) (owner, 2026-12-21) removes fixed writer count gates and places writers by measured headroom (`docs/specs/WRITER-PLACES-FROM-MEASURED-USE-NOT-A-FIXED-FORMULA.md`, "Decision sources"). That answers the item's open question Q-WRITER-CAP. There is no `fleet_cap` refusal.
- Stands already: the feeder refuses a start on its own hourly budget (`rust/plangraph-cli/src/feeder/mod.rs::refusals`, `token_budget:used/budget`; test `rust/plangraph-cli/tests/feeder_safety/live.rs::the_hourly_token_budget_refuses_with_its_reason`). It is per computer and not atomic. It stays unchanged.
- D-7207: Rust only. The keeper's claim is already wrapped from Rust by `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim/spec_gate.rs::bind_spec_gate`. No Python line changes.

## State and ownership

Keeper config, top level, optional: `"writer_token_budget": {"per_hour": 2000000, "estimate_per_claim": 100000}`.

- Decided: without the object, or without `per_hour`, nothing is bounded and nothing is written. `estimate_per_claim` defaults to 100000. A value that is not a positive integer writes one warning at start and leaves the budget off.
- Decided: the check applies to every claim of an item of kind `lane` in state `open`, for every role, spec claims included. Other items pass through.
- Used tokens = tokens of attempts whose `ended_at` is within the last 3600 seconds (`COALESCE(tokens_in, 0) + COALESCE(tokens_out, 0)`, so one missing count does not drop the other) plus `estimate_per_claim` for each open reservation.
- A reservation is an `audit_log` row written with the claim in the same transaction: `action='token_reserve'`, `key` the claimed key, `code` the new epoch as text, `msg` `at=<the transaction's now as float> estimate=<n>`. All keys of one batch claim share actor and `msg`, so they count once.
- A reservation is open for 3600 seconds from its `ts`. Only the writer's full charge closes it earlier: an attempt with `role` `implement` or `fix` of one of its keys (`COALESCE(attempts.key, attempts.item_key)`) that ended at or after `ts` with both token counts set. A release, another role and a partly or wholly unmetered attempt leave it open, so a writer that has not reported yet stays charged.
- A claim is refused when `used + estimate_per_claim > per_hour`. A later key of a request that already holds a reservation is admitted without a new check.
- Cast the SQL sum to `BIGINT`: PostgreSQL returns `numeric` for a sum of `bigint`.

## Call paths

- E1. Keeper `claim`, `claim-batch` and worker lease -> `store_verbs.py::VerbsMixin._commit_claim` (inside `_write`) -> new `claim/writer_budget.rs`. New `Python::bind_token_budget(class, settings)`, called in `refresh_preview/python/daemon.rs::run_daemon` after `bind_spec_gate`, wraps `_commit_claim` with `functools.partialmethod` and adds `token_budget: 409` to `api_routes.STATUS`. The wrapper reads the item first. It checks the budget before it calls the original, because a refusal after the original would leave the writes of a batch claim in place. It writes the reservation row after the original succeeded, with `store._audit`. It raises the refusal with `delivery::refused(py, "token_budget", "<key>: used U + estimate E exceeds per_hour B")`.
- E2. `feed --once` -> `feeder/adapters.rs::Adapters::claim` -> `feeder/workflow.rs::claim_batch`. `feeder/adapters/http.rs::http_error_body` maps status 409, route `claim`, code `token_budget` to `claim_held:token_budget: <message>`. `claim` turns that prefix into a new `ClaimError::Held(reason)`. `claim_batch` releases the claims it holds and ends the pass with `stopped("keeper_<reason>", failures)`. The feeder computes nothing of its own about this budget.

## Reuse

`spec_gate.rs` for the wrap pattern and `keeper(..)` call helper, `delivery::refused`, `store._audit`, `audit_log` and `attempts` as they are. No schema change.

## Tests

The new tests reuse the in-memory Store fixture of `spec_gate/tests.rs` (make `VERBS`, `repository`, `run`, `get`, `with_fixture`, `claim` `pub(in super::super)`) and add an `attempts` table and the `items` rows they need in the test script.

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::writer_budget::tests::two_hosts_contend_for_the_last_allowance. Asserts B1's single winner with `per_hour` of one estimate and two principals that both run `_prepare_claim` before either commits: exactly one gets an epoch, the other `token_budget`, and its item stays `open`. Fails on the base: both claim.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::writer_budget::tests::ended_attempts_of_the_last_hour_count. Asserts B2's window: tokens of an attempt ended 600 seconds ago refuse the claim, also with one of its two counts NULL; the same tokens ended 3601 seconds ago do not.
- X3. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::writer_budget::tests::a_batch_claim_is_charged_once. Asserts B3's single charge: three keys claimed in one request leave one estimate of use; the next claim stays refused after all three are released and after a writer attempt that lacks a count, and passes after one that reports both counts and fits.
- X4. E1, preserved. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::writer_budget::tests::without_the_setting_nothing_is_bounded. Asserts B4's unchanged claim: no refusal and no `token_reserve` row.
- X5. E2, changed. cargo target feeder_safety::live::a_keeper_token_budget_refusal_holds_the_pass. Asserts B5's report with a fixture curl that answers `claim` with status 409 and the body of `claim-refusal.json` (new switch in `feeder_safety_support/mod.rs`): the row's reason starts with `keeper_token_budget:`, `error` is false, one claim was tried and nothing was spawned. Fails on the base: the tick reports a Keeper error.

## Non-goals

No writer count cap. No change of the feeder's own budget, of attempt recording or of the keeper schema. No Python. No new verb.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Two claimants of the last allowance: one claim, one `token_budget`. | X1 |
| B2 | E1 | Only the last hour's ended tokens count against the budget. | X2 |
| B3 | E1 | One batch claim is charged once and stays charged until the writer's full charge or the end of the hour. | X3 |
| B4 | E1 | Without the setting the keeper claims as before. | X4 |
| B5 | E2 | The feeder reports the keeper's code and holds the pass. | X5 |

`docs/keeper-operations.md` gets one short section: the setting, the two refusal facts (which claims, what counts), and that every change of a value is recorded as an EXPERIMENT decision row with the old value, the new value and the measurement (refusals per day and tokens per day). `docs/writer-feeder.md` gets one sentence on `keeper_token_budget`.

Live, after the deploy (keeper restart), with psql on the keeper database and schema of the config:

`psql "$KEEPER_DSN" -c "SELECT code, COUNT(*) FROM audit_log WHERE action='claim' AND ok=0 AND ts >= to_char((now() AT TIME ZONE 'UTC') - interval '24 hours', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') GROUP BY code"`

The card's `check_cmd` passes.
