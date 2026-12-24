# KEEPER-STATE-WAITING

- plan_source. keeper item plangraph:KEEPER-STATE-WAITING (operator order of 2026-11-15, D-6022, D-6023). Source digest SHA-256 a750046bf67dc7d01eef38035ac319cb4052c706452871985037021f0161ba0a (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. a197e040a6156282661bc4ef62fb5c0f527b65ff2d12a0d2ef8660ddc54c04bf
- tree SHA-256. 5bc2587eac7fa3c5e689ccbc7e0bd1ec08c59e823242a9a456373b7312072e2f
- evidence_after_deploy. After the keeper restart with GO and `pull_requests_files` set, `plangraph keeper show <key of a queued PR>` prints its `waiting on:` line.

## Dispatch prerequisites

- Held at dispatch false

## Objective

An item whose pull request is reviewed but cannot merge yet shows as waiting, with what it waits for, in `show`, `ready`, `digest`, the web page and `resume-digest`, and alerts after six hours.

## Decision sources

- What stands: `plangraph pull-requests --out` writes per open PR its `items` and why it waits (`pull_requests.rs::reason`). The codes `in_queue`, `checks_running` and `decision_missing` occur only when the review no longer holds it. `KEEPER-READY-HONEST` is done.
- Decided: that collection is the one source. No second reading of GitHub or of reviews.
- Decided: `waiting` is derived, not stored. State, claims, leases and roles do not change. The keeper's Python stays as it is (D-7207); Rust wraps its read methods as `claim/spec_gate.rs` does.
- Decided: `GET /v1/snapshot` stays as it is, because it is cached by journal position. The web page gets the field from its publisher.

## State and ownership

New module `waiting.rs`: `derive(items, collections, now)` gives per key `{on, pr, since}`. `items` carry `key`, `state`, `depends_on`. A collection counts when its `schema` is 1 and `last_good_at` is at most 15 minutes old. A key waits when its state is `open`, `claimed` or `in_review` and a PR row lists it with one of the three codes. With several such rows the highest PR number wins. `on` holds, in this order:

1. every dependency whose state is neither `done` nor `cancelled`, sorted;
2. `batch` when the row lists two or more items;
3. `queue`, `ci` or `go` for `in_queue`, `checks_running`, `decision_missing`.

`since` is the row's `updated_at`. A merged PR is no open row, so its items stop waiting. Keeper config `pull_requests_files` is a list of paths; without it nothing changes anywhere. Stale or unreadable files give no waiting and the field `waiting_source: "stale"` in `ready` and `digest`.

## Call paths

- E1. Keeper. New `python/waiting.rs`, bound in `daemon.rs::run_daemon`, wraps `Store._show`, `Store._ready_groups`, `Store._digest` and the texts `fmt.show_text`, `fmt.ready_text`, `fmt.digest_text`. `show` gets `waiting_on` and the line `waiting on: …`. `ready` moves waiting rows out of every startable group into a group `waiting`, each with `waiting_on`; the pure move is `waiting.rs::regroup`. `digest` gets the same group as key, state, `waiting_on`.
- E2. Web. `live_page/web.rs::data` adds `waiting_on` to the items of `plan.json` from the `pull-requests.json` it publishes. `ui/src/data/plan.ts` reads it; `ui/src/graph/states.ts` gets the label `Waiting`; `ui/src/pages/ItemDetails.tsx` shows it with what it waits for. Filters and counts keep the stored state.
- E3. `plangraph resume-digest` takes `--pull-requests PATH` (repeatable) and lists held items that wait.
- E4. New oversight check `waiting`: one finding per key whose `since` is more than 6 hours old, naming PR and `on`.

## Reuse

`pull_requests.rs` output, `partialmethod` wrapping, the oversight check registry, the publisher's file list.

## Tests

- X1. E1, changed. cargo target plangraph-cli::waiting::tests::an_accepted_pr_with_an_unmet_dependency_waits_on_it. Asserts B1's waiting: dependency key first, then the code word. Fails on the base.
- X2. E1, changed. cargo target plangraph-cli::waiting::tests::a_batch_part_waits_on_batch. Asserts B1's waiting: a two-item row gives `batch`. Fails on the base.
- X3. E1, changed. cargo target plangraph-cli::waiting::tests::merged_done_failed_and_stale_rows_are_not_waiting. Asserts B2's absence: no open row, a done item, `check_failed` and an old file. Fails on the base.
- X4. E1, changed. cargo target plangraph-cli::waiting::tests::waiting_rows_leave_the_startable_groups. Asserts B3's groups. Fails on the base.
- X5. E2, changed. cargo target plangraph-cli::live_page::web::tests::switch::published_plan_items_carry_what_they_wait_for. Asserts B4's field in the released `plan.json`. Fails on the base.
- X6. E4, changed. cargo target plangraph-cli::oversight::checks::waiting::tests::waiting_over_six_hours_alerts. Asserts B5's finding: 7 hours alerts, 5 does not. Fails on the base.

The page's label has a Vitest case in `ui/src/data/data.test.ts`, run by the card's `check_cmd`. It fails on the base.

## Non-goals

No new stored state, no change of claim, close or review rules, no change of the collector's codes. Branches with a pushed head and no open PR are not judged.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A reviewed PR shows what its items wait for. | X1 X2 |
| B2 | E1 | A merged or finished item no longer waits. | X3 |
| B3 | E1 | `ready` offers only startable items and lists waiting ones apart. | X4 |
| B4 | E2 | The web page shows `Waiting` and the reasons. | X5 |
| B5 | E4 | An item waiting over 6 hours raises an alert. | X6 |
| B6 | E3 | The resume digest lists held items that wait. | judged: thin wrapper over derive / a held waiting key is printed with its reasons / the output in the PR body |

`docs/keeper-operations.md` gets the config key and the group, `deploy/README.md` says that `plan.json` gains `waiting_on`, `docs/site-config.md` gets the resume-digest flag, `docs/host-tools.md` the check. The card's `check_cmd` passes.
