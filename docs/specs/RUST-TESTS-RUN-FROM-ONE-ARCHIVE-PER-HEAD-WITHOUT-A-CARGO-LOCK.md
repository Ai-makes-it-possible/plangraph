# Share one nextest archive across Rust test runs of a head

plan_source — Supplied RUST-TESTS-RUN-FROM-ONE-ARCHIVE-PER-HEAD-WITHOUT-A-CARGO-LOCK item contract for sb10-1102, ordered on 21 December 2026. D-6962 and D-6965.

base commit — `38e38aaee`

card SHA-256 — `a77811bad50becb300835b945ccecd4d4238771373373e947906dfc852cef312`

tree SHA-256 — `4eee95f2b6567ab6d32fbbaa4269f8233605c8955cb329d951172f5b86bb6a6e`

evidence_after_deploy — On the controller run three review selections for one head, record one build event, three run IDs, archive bytes, build duration and at least two overlapping runs that took no Cargo target lease.

## Objective

Build each compatible Rust test archive once per host and execute repeated Rust test selections concurrently without Cargo target locks.

## Decision sources

The existing CI archive and partition checks cover purpose-built CI jobs. The local exact-head path still runs nextest listing and Rust tests under a `Held` Cargo target in `rust/plangraph-cli/src/fast_check_nextest.rs::run` and `rust/plangraph-cli/src/fast_check_target.rs::run_step`. Use one local cache key for canonical workspace identity, pinned Rust tree or proven input digest, exact toolchain, target, profile and normalized features. Include the effective Rust flags, nextest/build inputs and dependencies that change artifacts. Use CI only as a precedent for compatible archive execution. Review's Python launch path already reads the `review_archive.archive` field in `src/plangraph/spawner/service.py:769`; keep that contract and supply the same archive from the native review preparation path.

## State and ownership

One per-key producer takes the existing Cargo pool lease only while building the archive. Hold a separate archive publication lock during production and publish the complete immutable archive plus metadata atomically. A failed build leaves no reusable entry. Waiters recheck the complete artifact under the cache lock and run independently from private extraction directories. During execution protect archive retention with a read pin that never locks the Cargo target. Red runs and missing or incompatible tooling preserve the existing check-failure semantics. A corrupt completed entry is rejected under cache ownership and rebuilt once. Log the key identity, archive size and build seconds, distinguish reuse, and keep exact case counts and failures.

## Call paths

- E1. Fast checks, exact retries and the lander. Route Rust execution and its repeated exact-case passes through the archive runner from `rust/plangraph-cli/src/fast_checks.rs::execute` and `rust/plangraph-cli/src/fast_check_retry.rs::replay`. The existing lander callers `rust/plangraph-cli/src/land/join_check.rs` and `rust/plangraph-cli/src/land/tick_push.rs` inherit the behavior through fast-checks. Keep lint, compile baseline and Cargo commands that genuinely build on their normal lease path. Before extending the target router, relocate the contiguous inline test block from `rust/plangraph-cli/src/fast_check_target.rs:591` through `rust/plangraph-cli/src/fast_check_target.rs:762`, into the existing child module named at `rust/plangraph-cli/src/fast_check_target.rs:588`. Preserve their assertions and normal module-wide selection. Keep the parent at or below 1,000 lines without a size baseline change.
- E2. Native review preparation and test execution. `rust/pg-spawnd/src/review_cargo.rs::prepare` and `rust/pg-spawnd/src/cli_review.rs::prepare` obtain the same archive contract on the selected host. Give review subprocesses the authorized artifact and exact revision. Require archive execution for review test commands within the rollout scope. Resolve Q2 before handling manual or legacy review entry points.
- E3. Archive fixture relocation. Pass runtime `CARGO_MANIFEST_DIR` and `CARGO_BIN_EXE_*` using nextest workspace remap and extracted binaries. Establish the exact affected runtime fixture files through the inventory in Q1. Preserve compile-time `include_*` uses that represent compiled input.

## Reuse

Use a public entry in `pg-worker-core` for both callers, reusing the Cargo pool and build configuration. Keep the existing nextest harness listing rule by deriving it from the archive inventory. Use the existing Python affected selector and base replay from `rust/plangraph-cli/src/fast_check_replay.rs::verify`. Select exact archived Rust binaries and cases using the replay inventory, preserving the positive execution check and forbidding silent successes from empty selections.

## Tests

- X1 · E1 · B1 · new · `rust/worker-core/tests/nextest_archive.rs` · `concurrent_archive_consumers_build_once_without_target_lock`. With instrumented executables, concurrent callers share one build. Hold the target lease externally after publication and show both real runner paths execute in parallel. Change toolchain or features and verify an independent build.
- X2 · E1 · B2 · new · `rust/plangraph-cli/tests/fast_checks/nextest.rs` · `fast_checks_replay_archived_rust_without_changing_python_replay`. Assert exact failing Rust case selection on repeated passes, positive execution count, no runtime Cargo lock acquisition, unchanged base Python replay, and distinct infrastructure vs test failure.
- X3 · E2 · B3 · new · `rust/pg-spawnd/tests/review_nextest_archive.rs` · `review_uses_same_pinned_archive_for_two_seats`. Prepare two reviews via the native review door on one host. Assert reuse and execution against the requested head when each seat has a different checkout root.
- X4 · E3 · B4 · new · `rust/worker-core/tests/nextest_archive.rs` · `archive_runs_after_build_source_and_target_are_unavailable`. Build a relocatable fixture that reads both required runtime variable families, remove the build checkout and hide the Cargo target, then execute from independent remapped checkouts.

- X5 · E1 · B5 · changed · `rust/plangraph-cli/src/fast_check_target_tests.rs` · `rust_test_steps_require_a_positive_test_summary`. Move the existing base test from `rust/plangraph-cli/src/fast_check_target.rs:621` with the relocation block. Extend its positive-count assertion to archive execution and retain the build-path checks.

## Non-goals

No workflow changes. Affected Python tests and pytest base replay continue through their existing paths. CI partition and hang enforcement stay in their dedicated items.

## Acceptance

Require B1 to B5, a logged single producer and independent consumer timing, and a verified write set for any runtime fixture migration added at Q1. Resolve rollout scope before assigning the implementation.

For implementation, record the deploy step in `changelog.d/rust-tests-run-from-one-archive-per-head-without-a-cargo-lock-followup.md`. Generate the exact rule files in the card following `CONTRIBUTING.md:517`. Map `rust/worker-core/src/nextest_archive.rs` and `rust/worker-core/tests/nextest_archive.rs` to `docs/TESTING.md`. Map `rust/pg-spawnd/tests/review_nextest_archive.rs` to `docs/native-codex-writer.md`. Run the card check command on the designated work host.

## Open questions

- Q1. What Rust suite is in the first archive cutover? Options are all workspace fixtures in one change, or inventory and migrate tests reachable through the four named consumers in bounded batches. Default is bounded migration. The paths in this card cover the shared engine and entry points. Inventory compile-time fixture path consumers with `git grep`, classify compile-time inclusion versus runtime lookup, and add the exact affected runtime file paths to the approved card and tree before dispatch.
- Q2. How should review invocations reach an archive runner? Options are the existing supplied archive contract for managed review commands or a mandatory native review test wrapper for every review invocation. Default is the supplied artifact for managed commands first, with the wrapper scope requiring approval.
- Q3. What retention budget and compatibility policy should the local store use? Options are the existing host cache budget with immutable entries protected by read pins, or a separately configured archive quota. Default is a dedicated archive subdirectory under the existing cache budget, after the owner confirms eviction ordering and the supported nextest version.
