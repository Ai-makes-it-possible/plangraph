# KEEPER-REVERT-FALSE-CLOSE

- plan_source: Supplied Keeper brief for `plangraph:KEEPER-REVERT-FALSE-CLOSE` and D-7320 and D-7337.
- base commit: `20cecda0bf7ac62f33625362bef50fc3af294d11`
- card SHA-256: b81c773a96193661f4583898ac079a8e2b12fba43e9ea88c3334729239fa125e
- tree SHA-256: e8eb2e13a7ecd0362b008f3f43a4d45099e3aab4de81d2c719ef92dbc1520853
- evidence_after_deploy: Check an authorized recovery response against the new open epoch, the recorded decision and the original close history.

## Objective

Let an authorized router reopen a done item whose recorded automatic close had only spec-only delivery.

## Decision sources

`store_waiver.py::_auto_close_one` writes verified commit evidence with a source of merge-close and an exact list of landing object IDs. Select the latest terminal event and require its immediately preceding item event to be that verified evidence from the same actor and timestamp. Require a done row and a router principal, and verify the supplied decision with the same decisions adapter as `store_reopen.py::_reopen`. Classify every recorded landing for this key under the per-item delivery rule. Refuse a code landing, missing proof or unknown classification.

## State and ownership

Pin the done epoch and last terminal event during verification, then recheck both using the store's write context. Clear ownership, lease, reviewer and waiver, open a fresh epoch with round zero, and append the decision with a replayable `legacy_state_set` history row. That event's fold already resets these columns in `events.py::fold`.

Implementation is blocked on the protected migration. `schema_pg_baseline.py::pgk_locked` and its triggers refuse both appending an event and updating the item after a terminal close. The migration must authorize the exact recovery event, derive the lock from the latest terminal or recovery event and retain append-only history. The store's `_assert_unlocked` must use the resulting policy. Register the migration through `schema_pg.py::MIGRATIONS` so `land/keeper_schema.rs` detects it and the protected deployment workflow applies it. The runtime database role has no DDL authority.

## Call paths

Register the native write verb in the installed Keeper handler at daemon startup; let the existing authenticated writer and `store.py::_run` enforce scope and audit. Resolve old keys and the router profile through the same paths as other writes.

## Reuse

Use the existing store write context, hash-chained event append, race guard, exec ownership clear, decision adapter, per-item landing classifier, and Keeper command transport.

## Tests

Drive the native `KeeperHandler._write` dispatch with a PostgreSQL fixture after the protected migration. Assert a spec-only automatic close reopens with a decision ref, a code landing refuses, and an L1 principal refuses. Check the reopened item can pass both the store and database guards and its replay agrees with the stored row.

## Non-goals

Leave manual decision and review closes and the regular in-review reopen verb under their existing rules.

## Acceptance

```sh
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_revert_false_close
```
