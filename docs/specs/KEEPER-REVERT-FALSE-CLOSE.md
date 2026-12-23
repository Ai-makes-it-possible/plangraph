# KEEPER-REVERT-FALSE-CLOSE

- plan_source: Supplied batch item `plangraph:KEEPER-REVERT-FALSE-CLOSE`, D-7320, D-7337, D-7338, D-7342, D-7344, D-7406, D-7427 and the pipeline-plan-1106 ruling on Q5. This revision updates the design-reviewed spec already on main.
- base commit: `deb5b62c82c9`
- card SHA-256: 538f2b3b5014e4de4e0205c636784944eac53c177e680d89391f8c676f89e99c
- tree SHA-256: 0608a50d02600d622135a5e6fddbabe95d5b3b76e0f116f5522d1bafbbd64ccd
- evidence_after_deploy: Record schema version, unchanged key, the original close sequence, reversal sequence, reason and decision reference, restored state and one dependant's blocked readback. Rehearse with isolated PostgreSQL before any authorized live recovery.

## Objective

Let a router take a done item back to open under the same key, with an audited reason and decision and immediate dependency blocking. The decisions of attended-impl-1150 below replace the earlier design (D-7320, D-7562, D-7563).

## Decision sources

- No separate extension and no wait for KEEPER-EVENT-FOLD-AND-TERMINAL-LOCK-IN-RUST: the Keeper runs inside the Rust program, which replaces `Store._assert_unlocked`, `events.fold` and the automatic close proofs at startup and registers the route. No Python line changes.
- Every done item qualifies, whatever closed it (review, decision, answer, automatic close), a code landing included.
- The decision must be recorded in the decisions file, the check `reopen` uses.

## State and ownership

- One event type, `close_reverted`: reason, decision, `close_seq`, principal, new epoch and the highest decision number on file (`decision_floor`).
- The item becomes `open` with no claim, lease, delegate or reviewer, round 0 and epoch + 1. No earlier lifecycle is reconstructed. Events, reviews and evidence stay; evidence of the old epoch does not count again.
- A key is locked while its newest closing event is newer than its newest `close_reverted`; cancellation stays locked. The next close locks it again.
- Native migration 31 (`rust/plangraph-cli/src/keeper_revert_schema.rs`) replaces `pgk_locked`, lets the locked key accept `close_reverted` while its row is done and is applied or rolled back by `plangraph keeper-restart --revert-close`. Rollback is refused while a reverted key has no later close or cancellation. There is no separate recovery role.
- Readiness, waves and counts read the item row, so dependants block without new code.
- The automatic close counts a landing only when it is newer than the reversal, or when a standing GO row with a decision number above `decision_floor` binds its pull request and full head, by the rule that binds a GO to a named merge. A router `close_merged` is unchanged.
- One decision takes an item back at most once, also after a rehome: its earlier reversals and the automatic close read the present and every former key.
- A read of the decisions is used only while the configured file and its fetched `origin/main` blob are unchanged.

## Call paths

`plangraph keeper --as router revert-close KEY D-NNN --reason TEXT`, or `revert-close --from FILE` (`KEY<TAB>D-NNN<TAB>REASON`, one transaction per line) → `POST /v1/revert_close` (router only; reason of 1 to 500 characters, no control characters). A decision that already took the item back answers `already taken back by D-NNN (event N)` and writes nothing.

## Reuse

The native route and hook installation, `Store._run` authorization and audit, the protected native migration administration and the router profile transport.

## Tests

`rust/plangraph-cli/tests/keeper_merge_refresh/deployment/native/revert_close.rs` and `migration.rs` drive the installed binary against isolated PostgreSQL: each close kind, blocked dependants, the repeat, refusals, relocking, no automatic close from old commits, the list, a program without the hooks and the migration up and down.

## Non-goals

Changing item identities or edges, deleting evidence or history, changing `reopen`, rewriting reports of the earlier close and applying live reversals.

## Acceptance

The tests above pass on PostgreSQL. After merge and green CI the authorized restart applies migration 31; record the schema version, key, close and reversal sequences, reason, decision and one dependant's blocked readback.
