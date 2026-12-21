# LE-KEEPER-MESSAGES-WAIT-TEST-FLAKES-IN-THE-MERGE-QUEUE

- plan_source. Attended sb20 item 2, from attended-impl-1102 and pipeline-plan-1103 at 2026-12-21 13:20 UTC. SHA-256 of the supplied item paragraph 915de4a46d37958471b7dbd3e87b4bfa8208093131d2a6f9f48f2f0a155105bc. Packet only. Define the keeper item after the spec.
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. eedd8568d9cb792401d852c61a75830d7f48992a35fda467dafb6fb07085ed60
- tree SHA-256. c83c280ab64ff53215b8c1dcef69afd052bc605701490b2696366838628e51ef
- evidence_after_deploy. None. Test-only replacement, verified before merge.

## Objective

Replace the flaky message-wait timing assertion with a deterministic Rust regression that proves the wait releases the Keeper lock and re-reads state without a notification.

## Decision sources

The incident cites runs 50602729576, 50615235605 and merge-group run 50792745950, which dropped PR #1568. The parameterized test starts at `tests/test_keeper_messages.py:391`, uses a sleep to order work, and requires exactly one `request_timing` line at `tests/test_keeper_messages.py:407`. The base timing path can suppress a line when its timing sample is invalid (`src/plangraph/keeper/timing.py:381`). The incident establishes the zero-line assertion failure. Move the lock and reread invariant to a state-based check and the line count and attribution to an isolated timing check. Preserve the earlier K1 contract (`docs/specs/LE-KEEPER-SNAPSHOT-REBUILD-HOLDS-THE-GLOBAL-LOCK-CLIENTS-TIME-OUT.md`). Production timing retains its existing contract.

## State and ownership

The Rust fixture owns the wait barriers, simulated read state and worker lifetime. It also owns and restores the isolated timing sink and clock, with no dependency on shared stderr or wall-clock scheduling. Use a real `src/plangraph/keeper/timing.py::KeeperLock`. Pause just after the first empty read at the wait seam, with the listener unavailable. A different thread must acquire the same lock and publish a row while the poll is paused, before the barrier releases. Resume without sending a notification, and observe a newly executed read that returns the published sequence. Bound every wait and join, restore patched callables and release barriers on failure. The configured case opens a fresh fixture read view per pass and the legacy case reads the shared fixture store with its real lock.

## Call paths

- E1. Drive `src/plangraph/keeper/messages_poll.py::read_messages` through both branches in one Rust test. Enter the real timed dispatcher scope for the legacy case, as in `src/plangraph/keeper/api.py:173` and `src/plangraph/keeper/api.py:392`. Use the configured-mode entry from `src/plangraph/keeper/api_routes.py::send_messages`, which installs the unlocked timer, for the committed case. Use fixture callbacks to observe view identity and publish state. Exercise the real `outside_request_lock`, `_read` and poll loop. Use a fixture-local wait/clock callback with barriers and monotonic bounded deadlines.
- E2. Make one authenticated HTTP poll per mode through the existing route, with a ready row so the telemetry test requires no real wait. Enable timing, provide a deterministic finite monotonic clock at `src/plangraph/keeper/timing.py:15`, and capture `src/plangraph/keeper/timing.py::_output` in a fixture-local sink. Exercise the actual request timer and emitter in each mode. Clear capture for each request and inspect it only after dispatch unwinds. Keep this check separate from E1's cross-thread assertions.

## Reuse

Extend `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon_tests.rs::test_interpreter` usage in that file. It runs a child with exactly one selected test and checks the child test count. Bind fixture callbacks with the existing Rust/Python bridge. Keep the separate PostgreSQL poll/revocation regression in `tests/test_keeper_messages.py:412`.

## Tests

Both tests are new in `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon_tests.rs`. The renderer's `changed` marker covers the new Rust checks.

- X1. E1, changed. cargo target plangraph_cli::keeper_policy::refresh_preview::daemon::tests::keeper_messages_wait_releases_lock_and_rereads_without_notify. Asserts B1's result. Verify the first read was empty, a competing thread acquired the real lock and published during the pause, and a later read returned the new row. Check shared-store identity in legacy mode and distinct read-view identity in configured mode. Dropping the timed unlock or periodic reread fails the state check.
- X2. E2, changed. cargo target plangraph_cli::keeper_policy::refresh_preview::daemon::tests::keeper_messages_wait_emits_one_attributed_timing_record. Asserts B2's result. For each mode, require exactly one captured `request_timing` with `verb=messages` and `principal=router` as its final field, preserving the two assertions at `tests/test_keeper_messages.py:407` and `tests/test_keeper_messages.py:408`. Check the exact count and attribution only here.
- Remove the full parameterized block at `tests/test_keeper_messages.py:390` through its final assertion at line 409 in the same implementation PR. Both old cases retire through deletion only.

## Non-goals

Changes to polling behavior, production telemetry, listener policy and deploy units are outside this packet. Keep the Keeper Python sources in the read set read-only. D-7207 permits only deletion of the retired Python test in this packet.

## Acceptance

Run the card selector and require two passing Rust tests. Check that the Python diff removes only the named parameterized block. The base selects zero tests with these new Rust names.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | In both modes a concurrent writer acquires the lock during the wait, and the next read observes its row without notification. | X1 |
| B2 | E2 | Each legacy or configured poll emits one timing record attributed to its authenticated principal with deterministic timing and capture. | X2 |
