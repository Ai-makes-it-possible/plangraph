# MERGE-CLOSE-UNIT-SEEDS-ITS-CURSOR

plan_source: keeper digest for plangraph:MERGE-CLOSE-UNIT-SEEDS-ITS-CURSOR, writer brief fs1-1124
base commit: f8321a75122029dd7e6daf3793fbce4662d71e07
card SHA-256: 8662de144feda7a438b3c37fe2b95ae038cf95e97ef650706b9f2c4306b5f244
tree SHA-256: dedad5e03193d2e59f535c23847b54f2cbc8c82fcb23a88ac73e243da88349b3
evidence_after_deploy: One dry run of `plangraph merge-close --keeper-scope --dry-run` on the controller exiting 0.

## Objective

A first merge-close pass without cursor state completes instead of asking for a seed. Commit 2be43a2ee already does this; this item adds the direct test.

## Decision sources

`rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::run_pass` bootstraps when there is neither a seed nor a recorded cursor. The failure of 2026-12-20 predates that commit. D-7338, D-7399 hold the unit; only dry runs while the hold stands.

## State and ownership

The cursor state file is owned by the applying pass under its lock; a dry run does not write it.

## Call paths

E1 `plangraph merge-close --keeper-scope` to the keeper refresh pass to `options.rs::Options::seed`. The unit template needs no seed argument.

## Reuse

`options.rs::resume_cursor` and `merge_scope/cursor.rs::Ledger`.

## Tests

`options.rs::a_first_pass_without_cursor_state_bootstraps`; the apply path is `daemon_tests.rs::scheduled_bootstrap_uses_recorded_merge_and_closes_older_pending_work`.

## Non-goals

Lifting the hold. Changing the manual `merge-refresh --cursor-state` seed rule.

## Acceptance

The card check passes and the controller dry run exits 0.
