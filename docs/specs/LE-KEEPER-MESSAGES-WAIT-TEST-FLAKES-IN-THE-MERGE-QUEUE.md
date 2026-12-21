# LE-KEEPER-MESSAGES-WAIT-TEST-FLAKES-IN-THE-MERGE-QUEUE

- plan_source. `plangraph:LE-KEEPER-MESSAGES-WAIT-TEST-FLAKES-IN-THE-MERGE-QUEUE`, supplied by attended-impl-1104 on pipeline-plan-1103's orders.
- base commit. `8567caefd`.
- card SHA-256. 0fe565fb9ee04a19266a553dca9227a8d33828a917a3a1c1bc864cf7f898dc01
- tree SHA-256. b7971d85dbe52b439b63079ebf06a445cdef25a4f120fabbb91cb2cb5b1b2c00
- evidence_after_deploy. Retain 20 consecutive successful executions of the exact Rust case in CI with both read routes exercised on the hosted Postgres fixture, plus the merged revision and review ACCEPT.

## Objective

Replace the flaky Keeper message-wait assertion with a Rust regression that proves concurrent write progress and committed message visibility without a notification.

## Decision sources

- D-7207 permits deleting the Python test while new test logic goes in Rust. Remove both generated cases by deleting the decorator and complete definition of `tests/test_keeper_messages.py:391`. The supplied item names the failures, including the December 21 merge-group attempt that dropped a text PR. The base test sleeps before writing and counts one asynchronous `request_timing` line (`tests/test_keeper_messages.py:391`, `tests/test_keeper_messages.py:407`). The replacement asserts only lock and message state.
- Keep the adjacent `tests/test_keeper_messages.py:414`, including its authorization-revocation and deferred-audit checks. The new case takes over the two read routes in the deleted test. `docs/specs/LE-KEEPER-SNAPSHOT-REBUILD-HOLDS-THE-GLOBAL-LOCK-CLIENTS-TIME-OUT.md` owns production timing and read behavior. Its telemetry stays available under the existing contract.
- Test-Removal authority applies to the delivery commit under `docs/ci-gate.md:186`. The driver records the applicable operator D-id before implementation lands.

## State and ownership

The Rust test owns a disposable Keeper schema, thread synchronization and teardown. Use distinct fixture schemas for configured committed and legacy reads. Suppress only the message notification trigger in each test schema, keeping the real insert and append-only triggers. Restore fixture state by dropping the test schema. Supervise the Rust child with a hard deadline so a held lock or failed setup reports a failure and releases the fixture. Use a fixture-local PyO3 observation callback around the real first read, after the original read returns an empty result and has released its per-read lock. Release the Python interpreter lock while the first-read callback waits for the Rust writer, without depending on a sleep or telemetry output. Unblock the waiter on all failure paths and restore the original callable before server teardown.

## Call paths

Exercise authenticated GET `/v1/messages?since=0&wait_ms=...` twice, with and without the configured committed reader. The routes are `src/plangraph/keeper/api.py:171`, `src/plangraph/keeper/api_routes.py::send_messages` and `src/plangraph/keeper/api.py:391`. Both reach `src/plangraph/keeper/messages_poll.py::read_messages`, which keeps the outer request lock suspended via `src/plangraph/keeper/timing.py::outside_request_lock`. The legacy reader takes a short lock for each read. The configured reader opens a fresh committed transaction through `src/plangraph/keeper/messages_poll.py::_read`.

Once the original first read returns empty, send a valid authenticated POST `/v1/post_message` with a unique body, and require its committed response while GET is still paused. Resume the original waiter, then require the same GET to perform a later read and return exactly the new row and cursor. Confirm the reads took the requested route in both variants. A held global lock blocks the POST. Removing the reread leaves GET with an empty result or timeout. Keep the notification trigger disabled through the writer's commit. The trigger is defined at `src/plangraph/keeper/messages_schema.py:57`.

## Reuse

Use `rust/test_support/keeper_postgres.rs::command` for the proven test DSN and environment, and `tests/keeper_util.py::World` for fixture principals and storage. Invoke the existing Keeper server fixture from Rust through PyO3. `tests/test_keeper_snapshot_writer.py::_server` starts the real HTTP server with a committed read path. The existing Rust-only PyO3 style is in `rust/plangraph-cli/tests/apply_batch_support/stateful/keeper.rs::with_keeper`. The new case belongs to the existing `keeper_events` integration target so the workflow's archive and Keeper Postgres job already include it (`.github/workflows/tests.yml:814`, `.github/workflows/tests.yml:917`). Put all new synchronization, assertions and fixture calls in Rust. Strip the old test as a pure line deletion.

## Tests

| ID | File | Status | Test and required observation |
| --- | --- | --- | --- |
| E1 | `rust/plangraph-cli/tests/keeper_events/messages.rs` | new | `messages::wait_releases_lock_and_rereads_without_notify` drives the real GET and POST for both read routes. Require first read empty, POST committed while the wait is outstanding, then a later read returning the committed row with the right cursor. Exercise the test against a held-lock mutation and a missing-reread mutation in an isolated local checkout and restore the source afterward. |

## Non-goals

The production polling, authorized routes, metrics and notification policy stay under their existing owners. Workflow changes and a general retry mechanism belong to the CI latency item.

## Open question

- Q1. Which D-id authorizes removal of the replaced Python test? Default A, use the operator's test-removal decision for this item when supplied by the driver. Option B, obtain a test-removal decision specific to this delivery. D-7207 establishes the language boundary.

## Acceptance

Preview and run the exact Rust case in the `keeper_events` integration target. For each of 20 consecutive CI repetitions, require one executed case, both route assertions, and successful fixture setup. Use the existing Keeper Postgres shard's authorized DSN. A local missing-fixture skip cannot count as CI evidence. Record the run, attempt, test outcome and fixture markers for all repetitions. Verify the Python diff only deletes that one parametrized test. Require review ACCEPT and green CI after merge.
