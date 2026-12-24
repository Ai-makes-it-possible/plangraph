# LE-NO-KEEPER-VERB-FOR-AN-OPERATOR-ORDERED-STALE-CLAIM-AND-MERGED-CLEANUP

- plan_source. keeper item plangraph:LE-NO-KEEPER-VERB-FOR-AN-OPERATOR-ORDERED-STALE-CLAIM-AND-MERGED-CLEANUP (operator order of 2026-11-27, D-7046, D-7089, D-7090). Source digest SHA-256 1223b9a1262db4a6b332ff713e9e6413191b5226a2b01cc5ca6be4126ba4712d (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. e1da9763a167df77f3e107a9e1a6acdae295a4e49987b0e2b6e23395a2326b77
- tree SHA-256. 2afe161d65ebe7a76015ea70a0cf1b5261a3b2e358f0378f4d812196bf087f21
- evidence_after_deploy. With an operator D-id, run `plangraph keeper cleanup --decision-ref D-N --release <list of 51> --close <list of 28> --waive-seats` (the two lists of 2026-11-27), read the dry run, repeat with `--apply`, and record both reports.

## Dispatch prerequisites

- Held at dispatch false

## Objective

One command releases the stale review claims of a list and closes the merged items of a list, under one decision id, with a dry run first.

## Decision sources

- The item and its incidents: `release` takes only claimed items, and a token-closed item ends `in_review` with no single verb to finish it.
- What stands at the base, all in the keeper: `reopen` (router, `in_review` to `claimed` with a D-id) followed by `release`; `close_merged` with a GO row, or waiver-only with `waive_seats` equal to the decision id; `add_evidence_router` and `close_on_decision` for tier `none` and `operator_task` items; a default branch per project (`src/plangraph/keeper/config.py:83`).
- Decided: the missing part is one Rust client command that runs those verbs per listed key. The keeper is unchanged, so every role, state and merge check stays with it. Only a router token can apply.
- Decided: an item without a merge the keeper can prove stays open and is reported.

Open point (owner): may a commit or PR named by hand replace a missing `Plan-Item` trailer (`close-merged --sha`, `--pr`)? Options: (a) no, such an item needs a GO row naming the PR and head; (b) yes, as a later keeper item. Default: (a). This card builds (a).

## State and ownership

```text
plangraph keeper cleanup --decision-ref D-N [--release FILE] [--close FILE] [--waive-seats] [--apply]
```

A list file is JSON lines, each an object with `key`; other fields are ignored. At least one list is required. A bad line or a key in both lists exits 2 before any call. Without `--apply` no write verb is sent except `close_merged` with `dry_run`.

Release list, per key (`show`, and `activity` of one `snapshot` read):

| Condition | Row |
| --- | --- |
| state is not `in_review` | `refused not_in_review` |
| `lease_until` in the future | `refused live_lease` |
| an `activity` entry of the key within 48 h | `refused recent_activity` |
| the activity list is full (5000) and starts inside the 48 h | `refused activity_unknown` |
| else | `would_release`; with `--apply` `reopen` (reason: stale claim, D-N), then `release` with the returned epoch: `released` |

A failed `release` after `reopen` gives `reopened_not_released` with the keeper's message and the command `plangraph keeper release <key>`.

Close list, per key:

| Item | Calls |
| --- | --- |
| `done` | none, `already_done` |
| tier `standard` or `high` | `close_merged` (`decision_id` D-N, `waive_seats` D-N with the flag, `from_open` for an open item, `dry_run` unless `--apply`) |
| tier `none` or kind `operator_task`, `in_review` | `add_evidence_router` kind `decision`, `ref` `{"id":"D-N"}`, then `close_on_decision` with `decision_ref` D-N; dry run prints `would_close_on_decision` |
| any other | `refused` with tier, kind and state |

A keeper refusal becomes that key's row, with the keeper's code and text, and the next key runs. Output is one tab-separated row per key, `key result reason`, in file order, then the counts. Exit 0 when no row is refused or failed, else 1.

## Call paths

- E1. `rust/plangraph-cli/src/main.rs` handles `keeper cleanup` before `keeper` arguments go to the Python CLI. New module `keeper_cleanup.rs`: `run(env, args)` and the testable `cleanup(transport, clock, request)`. Calls go through `feeder::{Env, SlowKeeper, Transport}`.

## Reuse

`feeder::SlowKeeper` (keeper transport with a long limit for `close_merged`), the existing keeper verbs.

## Tests

In `rust/plangraph-cli/src/keeper_cleanup_tests.rs` with a fake transport.

- X1. E1, changed. cargo target plangraph-cli::keeper_cleanup::tests::a_dry_run_lists_exactly_the_keys_of_the_files_and_writes_nothing. Asserts B1's list: one row per key in file order, no write verb other than a `dry_run` close. Fails on the base.
- X2. E1, changed. cargo target plangraph-cli::keeper_cleanup::tests::apply_releases_only_a_stale_review_claim. Asserts B2's release: `reopen` then `release` with the new epoch; a live lease, recent activity and a cut-off activity list refuse. Fails on the base.
- X3. E1, changed. cargo target plangraph-cli::keeper_cleanup::tests::a_merged_item_closes_with_the_waiver_and_an_unmerged_one_is_refused. Asserts B3's close: `waive_seats` equals the decision id; a `merged_on_default_missing` refusal is the key's row and the next key still runs. Fails on the base.
- X4. E1, changed. cargo target plangraph-cli::keeper_cleanup::tests::a_tier_none_item_in_review_closes_on_the_decision. Asserts B4's close: the two calls in order. Fails on the base.

## Non-goals

No new keeper verb, no change of `close_merged`, of roles or of the reap timer. The list files are not put into the repository.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The dry run shows exactly the listed keys and changes nothing. | X1 |
| B2 | E1 | A stale review claim returns to open; a live one does not. | X2 |
| B3 | E1 | A merged item closes with the waiver recorded; one without a merge stays. | X3 |
| B4 | E1 | A tier `none` item in review closes on the decision. | X4 |

`docs/keeper-operations.md` gets the command and its rows. The card's `check_cmd` passes.
