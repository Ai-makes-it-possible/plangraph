# LE-KEEPER-MESSAGES-WAIT-TEST-FLAKES-IN-THE-MERGE-QUEUE

- plan_source. `plangraph:LE-KEEPER-MESSAGES-WAIT-TEST-FLAKES-IN-THE-MERGE-QUEUE`, supplied by attended-impl-1104 on pipeline-plan-1103's orders.
- base commit. `8567caefd`.
- card SHA-256. b4aae7f3677f61ddd09b84e55db8014c45f499f2e66d9ec29628d3c8ad8f5930
- tree SHA-256. e48c4ebb5f1271b4dd82426dc3e6138884324be60e4351917126a6c1e60c0700
- evidence_after_deploy. Retain 20 consecutive successful executions of the exact Rust case in CI with both read routes and their timing assertions exercised on the hosted Postgres fixture, plus the merged revision and review ACCEPT.

## Objective

Port the Keeper message-wait regression to Rust with deterministic coverage of lock release, committed rereads without notification, and request timing attribution on both read routes.

## Decision sources

- D-7207 places all new fixture logic and assertions in Rust. The D-7396 ruling from pipeline-plan-1103 on December 21 at 16:11 UTC resolves Q1 as B. Port the same assertions with a deterministic clock and delete the decorator and complete Python definition in the same pull request (`tests/test_keeper_messages.py:390`, `tests/test_keeper_messages.py:400`, `tests/test_keeper_messages.py:407`). The GO-REQ shows the Rust assertions on both routes, including exactly one message timing line per request whose suffix identifies the router. The operator supplies the delivery-specific `Test-Removal` D-id after seeing that proof (`docs/ci-gate.md:186`).
- Keep the adjacent case's authorization-revocation, deferred-audit and unlocked timing coverage (`tests/test_keeper_messages.py:414`, `tests/test_keeper_messages.py:479`, `tests/test_keeper_messages.py:480`). The production telemetry contract remains in `docs/specs/LE-KEEPER-SNAPSHOT-REBUILD-HOLDS-THE-GLOBAL-LOCK-CLIENTS-TIME-OUT.md`.

## State and ownership

The Rust test owns a disposable Keeper schema, thread synchronization and teardown. Use distinct fixture schemas for configured committed and legacy reads. Suppress only the message notification trigger in each test schema, keeping the real insert and append-only triggers. Restore fixture state by dropping the test schema. Supervise the Rust child with a hard deadline so a held lock or failed setup reports a failure and releases the fixture. Use a fixture-local PyO3 observation callback around the real first read, after the original read returns an empty result and has released its per-read lock. Release the Python interpreter lock while the first-read callback waits for the Rust writer, without depending on a sleep or telemetry output. Unblock the waiter on all failure paths and restore the original callable before server teardown.

In each isolated child, install a Rust-controlled monotonic clock for `timing.clock` (`src/plangraph/keeper/timing.py:15`). Advance it by a fixed 500 ms step after the POST has committed and before releasing the waiter. Keep the real monotonic clock for the poll deadline and the real deadlines for the writer and child (`src/plangraph/keeper/messages_poll.py:48`). Capture the rendered timing lines synchronously at `src/plangraph/keeper/timing.py::_output`, enabling `log_timing` and retaining the real request timer, emitter and production formatting. Wait for the GET handler to finish before inspecting the capture, then restore the clock and output sink. The timer flushes pending lines on exit (`src/plangraph/keeper/timing.py:465`, `src/plangraph/keeper/timing.py:477`).

## Call paths

Exercise authenticated GET `/v1/messages?since=0&wait_ms=30000` twice, with and without the configured committed reader. Bound the POST to 5 seconds from the first-empty-read signal. The poll's 30-second deadline starts before the first read and leaves room for writer completion and the 250 ms notification-free reread interval (`src/plangraph/keeper/messages_poll.py:36`, `src/plangraph/keeper/messages_poll.py:48`, `src/plangraph/keeper/messages_poll.py:69`). Bound the GET and fixture child using real deadlines. The routes are `src/plangraph/keeper/api.py:171`, `src/plangraph/keeper/api_routes.py::send_messages` and `src/plangraph/keeper/api.py:391`. Both reach `src/plangraph/keeper/messages_poll.py::read_messages`, which keeps the outer request lock suspended via `src/plangraph/keeper/timing.py::outside_request_lock`. The legacy reader takes a short lock for each read. The configured reader opens a fresh committed transaction through `src/plangraph/keeper/messages_poll.py::_read`.

Once the original first read returns empty, send a valid authenticated POST `/v1/post_message` with a unique body, and require its committed response while GET is still paused. Resume the original waiter, then require the same GET to perform a later read and return exactly the new row and cursor. Confirm the first and subsequent reads used the writer connection only in the legacy route and the separate committed transaction in the configured route. For each GET require exactly one rendered `request_timing` line with `verb=messages` the controlled `total_ms=500` and the `principal=router` suffix (`src/plangraph/keeper/timing.py:394`, `src/plangraph/keeper/timing.py:398`, `src/plangraph/keeper/timing.py:462`). The `messages` verb qualifies for timing output at any elapsed value (`src/plangraph/keeper/timing.py:19`, `src/plangraph/keeper/timing.py:384`). Keep the telemetry assertions separate from synchronization. A held global lock blocks the POST. Removing the reread leaves GET with an empty result or timeout. Keep the notification trigger disabled through the writer's commit. The trigger is defined at `src/plangraph/keeper/messages_schema.py:57`.

## Reuse

Use `rust/test_support/keeper_postgres.rs::command` for the proven test DSN and environment, and `tests/keeper_util.py::World` for fixture principals and storage. Invoke the existing Keeper server fixture from Rust through PyO3. `tests/test_keeper_snapshot_writer.py::_server` starts the real HTTP server with a committed read path. The existing Rust-only PyO3 style is in `rust/plangraph-cli/tests/apply_batch_support/stateful/keeper.rs::with_keeper`. The new case belongs to the existing `keeper_events` integration target so the workflow's archive and Keeper Postgres job already include it (`.github/workflows/tests.yml:814`, `.github/workflows/tests.yml:917`). Put all new synchronization, assertions and fixture calls in Rust. Strip the old test as a pure line deletion.

## Tests

| ID | File | Status | Test and required observation |
| --- | --- | --- | --- |
| E1 | `rust/plangraph-cli/tests/keeper_events/messages.rs` | new | `messages::wait_releases_lock_and_rereads_without_notify` drives the real GET and POST for both read routes. Require first read empty, POST committed while the wait is outstanding, a later read returning the committed row with the right cursor, the expected connection for every read, and one attributed message timing line with the controlled elapsed value per route. Exercise held-lock, missing-reread and missing or duplicate timing-output controls through the fixture seam. |

## Non-goals

The production polling, authorized routes, metrics and notification policy stay under their existing owners. Workflow changes and a general retry mechanism belong to the CI latency item.

## Acceptance

Preview and run the exact Rust case in the `keeper_events` integration target. For each of 20 consecutive CI repetitions, require one executed case, both route assertions, and successful fixture setup. Use the existing Keeper Postgres shard's authorized DSN. A local missing-fixture skip cannot count as CI evidence. Record the run, attempt, test outcome and fixture markers for all repetitions. Include both route assertions and their timing proof in the GO-REQ. Record the operator's delivery-specific `Test-Removal` D-id and verify the same pull request only deletes that one parametrized Python test. Require review ACCEPT and green CI after merge.
