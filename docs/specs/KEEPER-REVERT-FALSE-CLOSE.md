# KEEPER-REVERT-FALSE-CLOSE

- plan_source: Supplied Keeper brief for `plangraph:KEEPER-REVERT-FALSE-CLOSE`, D-7320, D-7337 and the pipeline-plan-1095 decision at 17:48 UTC, and D-7344 at 18:02 UTC.
- base commit: `62f18469978f25f556aed14177049805cbded663`
- card SHA-256: 7eb5d06cbfb5787b919e6d2688cb8cd78803528025a9ac4632c738bc77826a10
- tree SHA-256: 3a57ee7944b96270e1c11f7a0360ff4cff84a53aea590825b2fcf2c3977f8a90
- evidence_after_deploy: Record the migration version, the unchanged item key and close event, the restored state and the decision reference in the recovery event. Deployment and live writes are outside this build.

## Objective

Restore a falsely closed item to its pre-close state under the same key, with one audited router reversal.

## Decision sources

D-7344 makes [plangraph:KEEPER-EVENT-FOLD-AND-TERMINAL-LOCK-IN-RUST](KEEPER-EVENT-FOLD-AND-TERMINAL-LOCK-IN-RUST.md) a prerequisite before implementing this recovery. Its Rust fold and store guard are where recovery support will be added. The owner can authorize a Python exception. Until either path is cleared, the recovery stays at spec and probe.

`store_waiver.py::_auto_close_one` records the verified automatic close and its exact landing objects. Bind recovery to that terminal sequence and the immediately preceding close evidence from the same actor and time. Require a matching router principal, a recorded decision ref, and per-item spec-only classification for every closing landing. Refuse unknown or code delivery, a different terminal reason, and a second reversal of the same close.

## State and ownership

`schema_pg_baseline.py::pgk_locked` locks a key if its history contains any `review_passed`, `closed_on_decision` or `answered` event, or its current row is `cancelled`. `trg_events_locked_insert` rejects every new event kind for a locked key. `trg_items_locked_update` checks both old and new keys. `store.py::Store._assert_unlocked` mirrors the lock, and `store_reopen.py::ReopenMixin._reopen` requires `in_review`.

A versioned Rust migration under `keeper_restart.rs::restart` replaces the lock function and gives the insert trigger the event kind, actor role and decision reference it needs to authorize one `false_close_reverted` event. Ordinary event inserts and item updates remain refused while the current terminal close is in force. In one transaction the recovery validates the close sequence, appends its reversal with the cause and decision reference, and restores the pre-close state. The original terminal event and evidence remain in history. The migration records its version under the migration lock, checks the installed version on repeat, and restores the exact prior function and trigger on down.

## Call paths

The Rust router command reuses profile resolution and Keeper transport from `site/keeper_as/router_write.rs`. The authenticated Keeper route verifies the real router principal, then uses the Rust recovery transaction. The Python source stays frozen. The recovery preflight drives the normal Keeper replay and store lock on the proposed post-recovery history. Enable recovery only after both accept the audited restoration.

## Reuse

Reuse the per-item landing classifier, authorized decision lookup, protected restart's migration credentials, writer transaction and event hash chain.

## Tests

After the prerequisite lands, extend the Rust fold and guard for the audited event and exercise both against the proposed restored row and history on a disposable PostgreSQL database. If the compatibility check passes, drive the authenticated Rust route and test the prior-state restore, close history, refusal of a true close, missing decision, non-router and repeat reversal. Exercise ordinary terminal event and item write refusals, repeated application of the migration, and restoration of the original function on down.

The compatibility test `false_close_reverted_legacy_store_contract` confirmed the stop condition. With an open row and the original terminal event followed by `false_close_reverted`, `events.py::fold` reports the new event as unknown and replays the state as `done`. `store.py::Store._assert_unlocked`, called by `store_verbs.py::VerbsMixin._commit_claim`, still refuses the open row. This test ran the existing Python checks through Rust with an in-memory event fixture. The PostgreSQL fixture could not bind its private Unix socket in the sandbox. Keep the Rust probe ignored in regular CI until the recovery implementation or an owner-approved exception makes it pass. Run it explicitly with `-- --ignored --exact` while validating a candidate implementation.

## Non-goals

Keep all 42 keys in place. Build and test against scratch PostgreSQL only.

## Acceptance

```sh
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_events
cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test keeper_events contract::false_close_reverted_legacy_store_contract -- --ignored --exact
```
