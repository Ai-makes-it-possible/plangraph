# SPAWN-ADMIT-REVIEW-ROUTE

- plan_source. Keeper item plangraph:SPAWN-ADMIT-REVIEW-ROUTE as given in the spec brief; SHA-256 of its title line 544a53d3c8b3415a3d8c1962d9b242a65aa41b0ba93da47280168687cc95f4b4.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 168c411faebe49682e25bf2029029a7a8b22052025ffb28dc8064a7e3439a8ae
- tree SHA-256. 110e12473400bb3e5514c3feb7db400279182a676d31af1e5760780167e491de
- evidence_after_deploy. On the orchestration host after the install: run `pg-spawnd writer-review-route` with `--state` set to the host's plangraph state directory and, on stdin, a JSON object whose `repo` is the absolute path of the plangraph checkout. It exits 0, or exits 2 with a message that starts `review_route_unavailable:`.

## Dispatch prerequisites

- Held at dispatch false

## Objective

In work mode batch, a native writer, or a writer launched through `pg-spawnd`'s own spawn tool, starts only when a review leg of a family other than the writer's is not exhausted.

## Decision sources

- Work mode: `rust/pg-spawnd/src/work_mode_config.rs::configured_mode` of the writer's repository. Only `WorkMode::Batch` checks. `Auto` and `Piecewise` admit as today.
- Review route: `rust/pg-spawnd/src/placement.rs::route` with role `review`. It already reads the quota store and the leg states. Precedent: `rust/pg-spawnd/src/native_writer_review_route.rs::review_preflight`.
- Exhaustion: the rule of `src/plangraph/routing_support/liveness.py::provider_exhausted`, written again in Rust over the `skipped` rows of the plan (the Python stays as it is).
- Decided: refuse only when the plan has no leg AND that rule is true. An empty route for another reason (no harness installed) admits as today. An unreadable or failed route also admits: the check never stops every writer because the route command broke.
- Decided: the writer-quota half of the item stands already. The implement route drops limited legs, a native writer stops with exit 11 (`rust/pg-spawnd/src/native_writer_quota.rs::EXIT`) and the feeder counts account quota (`rust/plangraph-cli/src/feeder/quota.rs`). This item adds only the review half.
- Decided: "wait until the next quota reset" is done by the feeder's next tick. No queue record and no timer. The message carries each skipped leg with its reason, so the `quota_until` time is shown.
- Decided: a native writer's family is `openai` (`src/plangraph/spawner/overflow.py::native_spawn` records `writer_family='openai'`). A spawner writer's family is `first_leg.family` of its implement plan.
- Decided: a writer that is not native and that the Python server launches is not checked; no Python changes (D-7207).

## State and ownership

No new state, lock or reservation. A refusal happens before any claim (feeder) and before any run record is registered (`lane-admit`, spawn tool).

## Call paths

- E1. `pg-spawnd lane-admit` (`rust/pg-spawnd/src/lane_admit.rs::execute`): the door of every native writer launch (MCP, CLI, forwarded, queued).
- E2. The feeder tick: `rust/plangraph-cli/src/feeder/adapters.rs` `Launch::may_start` -> new verb `pg-spawnd writer-review-route --state DIR`. This runs before `claim_batch`, because a refusal raised inside the Python spawn reaches the feeder without a run receipt and would count as a failed start.
- E3. The spawn tool for a writer that is not native: `rust/pg-spawnd/src/spawn.rs::spawn`, both the explicit-checkout branch (before `placement::checkout_spawn`) and the branch after the implement plan.

## Reuse

- One function in `lane_admit.rs`, `require_review_leg(state, repo, writer_family)`, serves E1, E2 and E3. It builds the route arguments `{"role":"review","writer_families":[family],"card":{"repo":..,"estimate_tokens":300000,"repository_review_required":true}}` and calls `placement::route`.
- The verb reads `{"repo": "<absolute checkout>"}` on stdin, takes family `openai`, exits 0 to admit and 2 with the message on stderr. Dispatch it in `rust/pg-spawnd/src/cli.rs` next to `lane-admit`.
- The message is `review_route_unavailable: no review leg outside <family>: <leg> <reason>; ...` (at most 8 legs). Add `review_route_unavailable` to `lane_admit.rs::REASONS` and use `RefusalKind::Lane`.
- In `may_start`, after `start_disk::may_start_here` answers Ok: run the verb with `--state` set to the parent of the feeder state directory (`rust/plangraph-cli/src/feeder/runtime/command.rs` sets `.local/state/plangraph/feeder`). Exit 2 with that prefix becomes `NoStart::Full(message)`. Every other result is Ok.
- Declare the verb in `capabilities.d/SPAWN-ADMIT-REVIEW-ROUTE.toml` and describe the rule in `docs/placement-rules.md`. Add one sentence each to `docs/native-writer-progress-admission.md` and `docs/feeder-decision-evidence.md`.

## Tests

The route is faked with `PG_SPAWND_ADAPTER` (an absolute script that records its arguments and prints a plan). The work mode is set with `.plangraph/work-mode.json` in the fixture checkout.

- X1. E1, changed. cargo target lane_admit::batch_mode_refuses_a_writer_whose_review_legs_are_exhausted. Asserts B1's refusal: no leg and one `quota_until` skip gives exit 2, the prefix and the reset time.
- X2. E1, changed. cargo target lane_admit::one_free_other_family_review_leg_admits_the_writer. Asserts B2's admission: one leg admits and the route was asked with role review and `--exclude-family openai`.
- X3. E1, preserved. cargo target lane_admit::piecewise_and_auto_admit_without_a_review_route. Asserts B3's unchanged admission: the adapter is not run.
- X4. E1, changed. cargo target lane_admit::an_empty_route_without_exhaustion_still_admits. Asserts B2's admission: the adapter is run and the card is printed.
- X5. E2, changed. cargo target feeder::adapters::tests::an_exhausted_review_route_refuses_the_start. Asserts B1's refusal with a fake `pg-spawnd` on PATH: `may_start` returns `NoStart::Full`.
- X6. E3, changed. cargo target lane_admit::the_spawn_tool_refuses_a_batch_writer_without_a_review_leg. Asserts B1's refusal through `plangraph_agent_spawn` on a served `pg-spawnd` (see `rust/pg-spawnd/tests/empty_diff_spawn.rs`), with no launch.

## Non-goals

No Python change. The hand CLI `plangraph.spawner.cli spawn` of a non-native writer is not checked. No change to review routing, seat admission or the queue. No new quota reader.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 E2 E3 | In batch mode with every other-family review leg exhausted such a writer is refused with `review_route_unavailable`. | X1 X5 X6 |
| B2 | E1 | One usable other-family leg, or an empty route that is not exhaustion, admits the writer. | X2 X4 |
| B3 | E1 | Modes piecewise and auto admit as before. | X3 |
