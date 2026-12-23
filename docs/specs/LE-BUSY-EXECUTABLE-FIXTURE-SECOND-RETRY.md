# LE-BUSY-EXECUTABLE-FIXTURE-SECOND-RETRY

- plan_source. keeper item plangraph:LE-BUSY-EXECUTABLE-FIXTURE-SECOND-RETRY (CI run 51291033925 of pull request 1663). Source digest SHA-256 a691bdf9fe96065a67c9ebd259d02468c8be4ae192fe9c8ba339dca4e99df842 (of the item's block in the writer brief).
- base commit. 783d0716bd82eb34d8169a8c00943527220638e7
- card SHA-256. 823fcd64f5c7bb1b35141d4b7f97a2bc4b31692292d6cde22facb0f8940e6c9a
- tree SHA-256. ad076ff16534e8deb92869996d664fbeda2ab77538ee28cecd62e12b71bd7ee3
- evidence_after_deploy. None; test code only. The CI of the pull request is the evidence.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The busy-executable test fixture survives a second busy retry.

## Decision sources

Read from the code at the base, not reproduced:

- `rust/worker-core/src/executable_test_support.rs::busy::run_with_writer` writes one `RELEASED` byte to the child's input and drops the handle, which closes the input.
- `busy::wait_for_writer_release` prints the notice and reads one byte with `read_exact(..).unwrap()` on every call while `PG_TEST_DEPLOY_RETRY_SYNC=1`.
- `rust/worker-core/src/stall.rs::pause_host_command_retry` calls it at every busy retry and returns without sleeping when it answers true; `stall.rs::spawn_retrying_with` tries 6 times.
- A concurrent fork of another test can inherit a write handle of the fixture for a short time. The program is then busy again, the second call reads end of input and panics with `failed to fill whole buffer`.

Exists: the fixture, the retry, the one integration test. New: the callback asks once.

Decision: ask once, later retries only wait (the first of the two options of the item). A process-wide flag is set on the first call; a later call returns false, so `pause_host_command_retry` sleeps its normal pause. Answering every retry would need the parent to read the notices while it waits and would still spin without a pause. `stall.rs` and the product code stay unchanged, and no time limit or retry count changes.

## State and ownership

One `AtomicBool` in `busy`, owned by the CLI process under test. It only exists with the `test-support` feature on Linux.

## Call paths

- E1. `land/deploy_host.rs::RealSys::run` -> `stall.rs::pause_host_command_retry` -> `executable_test_support.rs::busy::wait_for_writer_release`, driven by the tests of `deploy_host_check`.

## Reuse

Keep `Writer::hold`, `release`, `BUSY` and `RELEASED`. `run_with_writer` becomes `run_with_writer_then(command, executable, || {})`; the new function calls its closure after it has sent the release. Move the flag and the input into an inner function so a unit test can drive it.

## Tests

- X1. E1, changed. cargo target pg-worker-core::executable_test_support::busy::tests::a_second_retry_does_not_read_input. Asserts B1's one read: the first call reads the byte and returns true, the second returns false and reads nothing (inner function); fails on the base.
- X2. E1, changed. cargo target deploy_host_check::a_second_writer_past_the_first_release_passes. Asserts B1's command success: a second `Writer` holds the fixture before the start and the closure releases it 30 ms after the first release. On the base the immediate second attempt is busy, the callback reads end of input and the command fails; with the change the growing pauses (280 ms in total) cover the hold. X1 is the proof that always fails on the base; this test can pass there when the CLI is descheduled for those 30 ms.
- X3. E1, preserved. cargo target deploy_host_check::staged_process_reader_does_not_block_host_binary_deployment. Asserts B2's unchanged behaviour.

## Non-goals

No longer time limit, no more retries, no ignored or serialised test, no product code change.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A second busy retry does not end the command. | X1 X2 |
| B2 | E1 | The existing test passes 200 times in a row with the other tests of its binary in parallel (the loop of `check_cmd`). | X3 |

The card's `check_cmd` passes.
