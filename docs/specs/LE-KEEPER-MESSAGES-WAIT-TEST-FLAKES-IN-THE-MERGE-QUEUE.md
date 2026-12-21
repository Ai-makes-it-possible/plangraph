# LE-KEEPER-MESSAGES-WAIT-TEST-FLAKES-IN-THE-MERGE-QUEUE

- plan_source. Attended sb20 packet from attended-impl-1102, pipeline-plan-1103 ruling of 2026-12-21 13:20 UTC. Packet only. The keeper item is defined after the spec.
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 7306d9f5ec00871271246b2a81df987a0c1d9bc97e0e8818f7edb6202d9cf146
- tree SHA-256. 790d5d4d5c1a9e6e3cec5f6527b88d5a9c22f3e1ed8a8092ffa47eb0e4946ef0
- evidence_after_deploy. None. Test-only replacement, verified before merge.

## Objective

Replace the flaky message-wait timing assertion with a deterministic Rust regression that proves the wait releases the Keeper lock and re-reads state without a notification.

## Decision sources

The incident cites runs 50602729576, 50615235605 and merge-group run 50792745950, which dropped PR #1568. The parameterized test starts at `tests/test_keeper_messages.py:391`, uses a sleep to order work, and requires exactly one `request_timing` line at `tests/test_keeper_messages.py:407`. The base timing path can suppress a line when its timing sample is invalid (`src/plangraph/keeper/timing.py:381`). The incident establishes the zero-line assertion failure. Supersede that assertion with state-based coverage of the lock and reread invariant in the earlier K1 spec (`docs/specs/LE-KEEPER-SNAPSHOT-REBUILD-HOLDS-THE-GLOBAL-LOCK-CLIENTS-TIME-OUT.md`). Production timing retains its existing contract.

## State and ownership

The Rust fixture owns the wait barriers, simulated read state and worker lifetime. Use a real `src/plangraph/keeper/timing.py::KeeperLock`. Pause just after the first empty read at the wait seam, with the listener unavailable. A different thread must acquire the same lock and publish a row while the poll is paused, before the barrier releases. Resume without sending a notification, and observe a newly executed read that returns the published sequence. Bound every wait and join, restore patched callables and release barriers on failure. The configured case opens a fresh fixture read view per pass and the legacy case reads the shared fixture store with its real lock.

## Call paths

E1. Drive `src/plangraph/keeper/messages_poll.py::read_messages` through both branches in one Rust test. Enter the real timed dispatcher scope for the legacy case, as in `src/plangraph/keeper/api.py:173` and `src/plangraph/keeper/api.py:392`. Use the configured-mode entry from `src/plangraph/keeper/api_routes.py::send_messages`, which installs the unlocked timer, for the committed case. Use fixture callbacks to observe view identity and publish state. Exercise the real `outside_request_lock`, `_read` and poll loop. Use a fixture-local wait/clock callback with barriers and monotonic bounded deadlines.

## Reuse

Extend `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon_tests.rs::test_interpreter` usage in that file. It runs a child with exactly one selected test and checks the child test count. Bind fixture callbacks with the existing Rust/Python bridge. Keep the separate PostgreSQL poll/revocation regression in `tests/test_keeper_messages.py:412`.

## Tests

- X1 new. `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon_tests.rs`, `keeper_messages_wait_releases_lock_and_rereads_without_notify` (E1). Assert the first read was empty, the other thread acquired the lock and published while the poll was paused, and a second read returned that row. Check shared-store identity in legacy mode and distinct read-view identity in configured mode. Removing the timed unlock must fail the lock assertion, and dropping the periodic reread must fail the state assertion.
- Remove the full parameterized block at `tests/test_keeper_messages.py:390` through its final assertion at line 409 in the same implementation PR. Both old cases retire through deletion only.

## Non-goals

Changes to polling behavior, production telemetry, listener policy and deploy units are outside this packet. D-7207 permits only deletion in the Python test file.

## Acceptance

Run the card selector and require one passing Rust test with both branches exercised. Check the Python diff contains only removal of the named parameterized test. The exact Rust selector finds zero tests on the base, and the implementation acceptance requires one.
