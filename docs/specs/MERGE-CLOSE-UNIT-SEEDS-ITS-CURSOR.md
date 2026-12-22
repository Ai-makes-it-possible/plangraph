# MERGE-CLOSE-UNIT-SEEDS-ITS-CURSOR

- plan_source. Item text for `plangraph:MERGE-CLOSE-UNIT-SEEDS-ITS-CURSOR` in writer brief fs1-1124, SHA-256 420564f434aa15c590fd60d8b0469f346dd6e16a127d4fab9cf5251a286a3d3e.
- base commit. f8321a75122029dd7e6daf3793fbce4662d71e07
- card SHA-256. 3c080bc378a8e0eda728a4644435c516b0c18637bea0924aaa823354d38f06f3
- tree SHA-256. 677c85f6908d71fc2f8a05deb510fdd90aa15650487432ea2d0cc289534665a5
- evidence_after_deploy. One dry run of `plangraph merge-close --keeper-scope --dry-run` on the controller exiting 0.

## Objective

A first merge-close pass without cursor state completes instead of asking for a seed. Commit 2be43a2ee already does this; this item adds the direct test.

## Decision sources

`rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon.rs::run_pass` bootstraps when there is neither a seed nor a recorded cursor. D-7338 and D-7399 hold the unit; only dry runs while the hold stands.

## State and ownership

The cursor state file is owned by the applying pass under its lock; a dry run does not write it.

## Call paths

- E1. `plangraph merge-close --keeper-scope` to the keeper refresh pass to `options.rs::Options::seed`. The unit template needs no seed argument.

## Reuse

`options.rs::resume_cursor` and `merge_scope/cursor.rs::Ledger`.

## Tests

- X1. E1, preserved. cargo target lib::keeper_policy::refresh_preview::options::tests::a_first_pass_without_cursor_state_bootstraps. Asserts B1's observable result.

## Non-goals

Lifting the hold. Changing the manual `merge-refresh --cursor-state` seed rule.

## Acceptance

The card check passes and the controller dry run exits 0.

| ID | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A first pass without seed or cursor bootstraps. | X1 |
