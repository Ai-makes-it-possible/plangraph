# LEG-EFFORT-LEVELS-SPAWNABLE-WITHOUT-EFFORT-DECISION

- plan_source. Keeper item plangraph:LEG-EFFORT-LEVELS-SPAWNABLE-WITHOUT-EFFORT-DECISION as given in the spec brief, D-6985 D-7145; SHA-256 of its title line 4fd1b26b6d49d54aff786390c1e8d3b4ca06324298c808835bf5a066885a689a.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 5dde5a56bf5a31428360968b425d412ee0c1fb29415d6ad282f12ff32495c28e
- tree SHA-256. 66c77dd791559526b4e71d0c7d9974992b1915e01d0bc6c9b527f22a30376ea9
- evidence_after_deploy. On a Windows worker host with a ChatGPT login, one `plangraph_agent_route` call to the `pg-spawnd` server for role implement shows the sol Codex legs in `skipped` with `model_unsupported_for_login`.

## Dispatch prerequisites

- Held at dispatch false

## Objective

No GPT effort level needs a per-run decision, and in `pg-spawnd` the effort spellings of Sol work as overrides and a login that refuses Sol skips it by name.

## Decision sources

What stands on the base: the legs `cx-gpt-6.2-sol-{low,medium,high,xhigh,max}` and `cx-gpt-6-luna-{...}` exist. `codex_leg_effort` refuses high, xhigh and max without `card.effort_decision`. `writer_effort` accepts only medium, high and xhigh, and asks a decision for all but high. The catalog query has no Sol effort row, so `model: gpt-6.2-sol-high` is refused with `catalog row`.

Decided:

- E1 is a pure Python deletion: the `elevated` line, the whole `if` block under it, the docstring line and `import re`. `card.effort`, when set, wins over the leg's suffix. `effort_invalid` stays.
- `writer_effort` accepts low, medium, high, xhigh and max without a decision. The default stays high.
- `card.effort_decision` stays allowed and is still copied into run records; nothing asks for it.
- `models["gpt-6.2-sol"].effort_ladder` in the registry becomes `["low","medium","high","xhigh","max"]`.
- `leg_ref::admit` turns a `leg` or `model` spelled `gpt-6.2-sol-E`, `cx/gpt-6.2-sol-E`, `cx-gpt-6.2-sol-E` or `omniroute/cx-gpt-6.2-sol-E` (E from that ladder, compiled in with `include_str!`) into `leg: cx-gpt-6.2-sol-E`, drops `model`, and returns before any catalog lookup, in every `leg_ref` mode. A role other than implement is left unchanged. An exact other leg id (`gpt-6.2-sol-medium`) is left unchanged. `leg` and `model` that name different efforts are refused.
- Windows: the accepted model id is not known, so the leg is skipped, not renamed. When `pg-spawnd` runs on Windows and `$CODEX_HOME/auth.json` (default `.codex` in the user profile) shows a ChatGPT login (`auth_mode` is `chatgpt`, or no `auth_mode` and a `tokens` object), `route` removes every leg with harness `codex` whose model, without `omniroute/`, `cx-` and the effort suffix, is `gpt-6.2-sol`. It adds a `skipped` row with `model_unsupported_for_login`, and moves `first_leg` and `review_seats` to the legs that are left. A pinned leg that is removed, or an empty route, is refused with that reason. An unreadable file skips nothing. No token value is read into any output.

Open point (owner): the server in `.mcp.json` is the Python one, so the spellings and the Windows skip act only through `pg-spawnd`. Options: (a) accept that, default, and build this; (b) grant a D-id for the Python lines that call the two Rust functions. With E1 an override that names the leg id or `omniroute/cx-gpt-6.2-sol-E` works on both servers.

## State and ownership

The route plan is rewritten by `pg-spawnd` only. Codex owns its auth file; it is only read.

## Call paths

- E1. `route_policy.py::codex_leg_effort`, reached from the route, the override and `launch_spec.build`.
- E2. `native_writer_host.rs::writer_effort`, reached from `check_launch_card` and the writer supervisor.
- E3. `leg_ref.rs::admit`, reached from spawn and route.
- E4. `placement.rs::route`, before its early return for pinned and non-review routes.

## Reuse

The effort legs, `codex_model`'s stripping rule, and the plan rewrite that `review_health::demote` already does.

## Tests

The four refusal cases that use `xhigh` today use `"effort":"turbo"` with `effort_invalid` instead, so they still prove that a bad card is refused before a run is registered.

- X1. E1, changed. cargo target codex_effort::every_effort_leg_passes_without_a_decision. Asserts B1's returned leg effort for each Sol and Luna effort leg from a card without `effort_decision`.
- X2. E2, changed. cargo target native_writer_host::tests::writer_effort_needs_no_decision. Asserts B2's five accepted values.
- X3. E2, preserved. cargo target native_writer_host::tests::writer_effort_refuses_an_unknown_value. Asserts B3's `effort_invalid`.
- X4. E3, changed. cargo target leg_ref::tests::a_sol_effort_spelling_becomes_its_leg. Asserts B4's rewritten arguments for all four spellings, with a catalog that panics if asked.
- X5. E3, preserved. cargo target leg_ref::tests::another_leg_id_is_left_alone. Asserts B5's unchanged `gpt-6.2-sol-medium`.
- X6. E3, changed. cargo target leg_ref::tests::the_registry_lists_every_sol_effort. Asserts B6's five values.
- X7. E4, changed. cargo target codex_login::tests::a_windows_chatgpt_login_skips_the_sol_codex_legs. Asserts B7's removed legs, reason and new first leg.
- X8. E4, preserved. cargo target codex_login::tests::other_hosts_and_logins_keep_the_plan. Asserts B8's equal plan.

## Non-goals

No change to which legs a route prefers, to review-seat policy (`seats.py`, `route_policy.json`), or to Luna and Astra on Windows. No registry model entry for Luna.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Each Sol and Luna effort leg is admitted without `card.effort_decision`. | X1 |
| B2 | E2 | The native writer takes any of the five efforts without a decision. | X2 |
| B3 | E2 | An unknown effort value is still refused. | X3 |
| B4 | E3 | Through `pg-spawnd`, an override that spells a Sol effort row runs that leg. | X4 |
| B5 | E3 | Other leg ids are not rewritten. | X5 |
| B6 | E3 | The registry names every Sol effort. | X6 |
| B7 | E4 | On Windows with a ChatGPT login the `pg-spawnd` route skips the Sol Codex legs with `model_unsupported_for_login`. | X7 |
| B8 | E4 | On Linux, or with an API key, the route is unchanged. | X8 |
