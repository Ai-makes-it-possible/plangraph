# LE-WRITER-SANDBOX-CANNOT-RUN-TESTS-REVIEW-HAS-NO-OBSERVED-RUN

- plan_source. Keeper item `plangraph:LE-WRITER-SANDBOX-CANNOT-RUN-TESTS-REVIEW-HAS-NO-OBSERVED-RUN`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `99243ee8009de3a8b3e9d05f43b1ef3027db75bb939801301f8bdec4708de9f7`.
- tree SHA-256. `52c2a2519ded5454d8a94e30de7ffceb7d9502c1bc4eda6b961e82079d9c1655`.
- evidence_after_deploy. Record a native writer and an isolated split review on the affected platform, including interpreter and Git-write probes, exact reviewed head and identical receipt ID on every part.

## Objective

Run the batch's affected tests on its pinned review head and attach one bounded, attributable result to every review input.

## Decision sources

- The item digest reports interpreter resolution and Git lock failures in the legacy helper path. Native writers already resolve Git directories and construct sandbox roots in rust/pg-spawnd/src/native_writer_host.rs:221–230. Keep those exact roots and verify access using the actual worktree and a disposable index in the fixture. Select the supported repository interpreter with rust/worker-core/src/env_check.rs and reject a path incompatible with the worker OS. A host may run the tests on behalf of a review sandbox using the existing bounded worker runner, subject to the same repository authorization and scope as ordinary worker checks.
- The source of test commands is the checked-in affected-test configuration and the repository identity approved for the worker, never prose in a review prompt or command text supplied by a seat. Resolve review range from rust/pg-spawnd/src/review_part_scope.rs::resolve and rust/plangraph-cli/src/review.rs::execute_range. Run the existing changed-test selector at the exact base/head, including Rust tests and existing Python suites in repos that use them. Record a selector-proven empty selection as such. Infrastructure failure and test failure are different outcomes.
- D-7207 freezes repository Python. Use the current configured interpreter to execute existing Python tests. Write all new selection glue and tests in Rust. Do not modify an external stopgap script in this repository.

## State and ownership

The worker owns one test replay per accepted exact range and test policy. Use a disposable checkout at the full resolved head, without changing the writer checkout or widening the reviewer's writable roots. Bind the receipt to repository identity, base, head, selector policy and the actual tested commands. Record execution status, counts where available, exit status and bounded redacted output. Publish atomically only after checkout identity is rechecked. A crash leaves no valid receipt. A new head or policy cannot reuse an earlier receipt. Reusing an exact receipt across parts and transport retries prevents test duplication. A failed execution or unavailable interpreter is explicit and conveyed to review as such. A client cannot populate the receipt field with self-reported stdout.

## Call paths

At review dispatch, resolve scope and budget first. Invoke the worker replay once for real whole and split dispatch through the existing review scope, covering rust/plangraph-cli/src/review.rs::review_group and the direct daemon review-parts request. Preview and dry run do not execute tests. Append a bounded observation block while budgeting the common prompt, before adding part-local bytes, and include its identity and outcome on each attempt including reconnect. If structured evidence cannot fit or be verified, refuse the dispatch with a replay-specific outcome rather than silently dropping it. Preserve isolation for tool-denied and inline-only legs. Keep the writer launch path's Git proof tied to that checkout's canonical Git dirs, with no broad read or write grants.

## Reuse

Use review_part_scope.rs::plan and ::attach, review_part_executor.rs::run, rust/worker-core/src/review_split.rs::format_review_prompt, the repository interpreter probe and affected selector, the worker's bounded subprocess runner, and the current sandbox root builder. Ensure the budget and rendering consume the same observation bytes.

## Tests

- `observed_tests_reach_every_part_at_the_exact_head` sends split and single requests through the worker. Instrument a deterministic Rust test runner fixture and assert one replay, identical receipts in all prompts, stale and forged claims refused, and a changed head causing another replay.
- `observed_tests_distinguish_empty_failure_and_unavailable` tests selector-empty success, nonzero test exit, timeout and unreadable interpreter, plus no execution on preview. Verify redaction and a bounded prompt.
- `observed_tests_resolve_worker_interpreter_and_git_dirs` drives native admission with a linked Git worktree, asserts a disposable index write beneath its exact Git dir and refusal outside allowed writable roots. Include a foreign-platform interpreter path and existing shell adapter output.

## Non-goals

Replacing repository test suites, global sandbox exceptions and verdict policy changes are outside scope.

## Acceptance

Run both Rust targets in the card. Obtain an observed run for a changed-test range on the affected platform, verify the Git and interpreter probes, and confirm every seat receives its receipt. The stopgap owner can retire the external script after this readback.
