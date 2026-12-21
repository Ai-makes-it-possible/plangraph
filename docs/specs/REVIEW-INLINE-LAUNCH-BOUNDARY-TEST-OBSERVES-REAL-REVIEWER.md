# REVIEW-INLINE-LAUNCH-BOUNDARY-TEST-OBSERVES-REAL-REVIEWER

- plan_source. Operator item the review inline-launch boundary test drives the real runner with a fixture reviewer that reports its own cwd, exact HEAD and empty remote list SHA-256 7b4298fda9f6d69bcdeb955949715ccd98f8a9432364862a11ce7212b7762c65
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. f19aaa704f6d2ab08887eb014202ca30745ebc209bba376cddfa3c55f72c4d3c
- tree SHA-256. 4e61bda503e7943d6e6efd8fdb35ec2dd67115d2ab5d8c2f3b66005f9246bf9a
- evidence_after_deploy. No deployment is needed for the local fixture regression.

## Objective

Prove the receiving spawner starts a real fixture reviewer in a detached checkout at the exact requested head with zero Git remotes.

## Decision sources

- The source title in the sb2 handoff of 2026-12-21 at 10.33 UTC is “the review inline-launch boundary test drives the real runner with a fixture reviewer that reports its own cwd, exact HEAD and empty remote list”. The header digest covers the UTF-8 title with its trailing newline. The supplied Why, How and Done govern the scope.
- The b154 review flags `e978bd3f:tests/test_spawner_review_tools_inline_launch_boundary.py:285`. Main still assigns a mocked `service.runner.spawn`. That mock reads the parent-selected checkout and does not observe a subprocess; its assertions cover a different boundary.
- Pin separate base and head commits on the receiving fixture repo. Give the source checkout a fixture remote and advance its branch after pinning. Use a Rust fixture executable compiled from `rust/pg-spawnd/tests/fixtures/review_inline_witness.rs` inside the test's temporary directory and selected via the same harness discovery as the real runner. It reports its own canonical cwd, `git rev-parse HEAD`, and the output of `git remote`.

## State and ownership

- Use temporary per-test state and repository and keep fixture witness output apart from the review tree. Require a real child witness and nonempty parsed cwd/head fields before evaluating the empty remote list. Assert child cwd differs from the receiving/original checkout, and use existing lifecycle teardown.

## Call paths

- E1. Drive the real receiving review spawn through its CLI/service boundary with an inline request and repository tools, exercising actual runner process creation. Stand in only for the external reviewer executable. Host admission may use hermetic fixture inputs, while checkout, launch, and cleanup use the real boundary.

## Reuse

- Reuse the existing real launch fixture pattern at `rust/pg-spawnd/tests/agy_review_spawn.rs` and the lifecycle in `rust/pg-spawnd/src/cli_review_checkout.rs::isolate` only where that is the actual receiving path. Preserve the wider Python suite.

## Tests

- X1. E1, changed. cargo target review_inline_boundary::reviewer_process_witnesses_pinned_detached_remote_free_checkout. Asserts B1's a fixture child actually starts and witnesses the expected cwd, detached exact HEAD and an empty remote list. Test file `rust/pg-spawnd/tests/review_inline_boundary.rs` (new).

## Non-goals

- Keep test changes in Rust. A missing new Cargo target on the historical commit cannot count as the regression failing. Overlay the fixture source there and capture the first failed boundary assertion after the real runner is reached.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The fixture verifies a fixture child actually starts and witnesses the expected cwd, detached exact HEAD and an empty remote list. | X1 |

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test review_inline_boundary`

Document the receiving test and its historical reproduction in `docs/SPAWNER.md`.

Before dispatch, expand `docs-map.d/<fragment>.map` in the implementation card and tree to one exact source-keyed row per new Rust file without a matching committed rule. Derive each path with the public `rust/worker-core/src/writer_docs_map.rs::fragment_path` export and map the source to its write-set guide.

## Open questions

- Which deployed receiver should the historical regression target if both remain reachable? Options are the same Python service and Runner identified by b154 or the native receiving path if it now owns that production request. Default to the exact b154 receiver. If the fixture passes after transplant to e978bd3f, record the verified historical gap or request a revised Done condition rather than manufacturing failure.
