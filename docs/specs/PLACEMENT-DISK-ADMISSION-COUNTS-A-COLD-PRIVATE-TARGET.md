# PLACEMENT-DISK-ADMISSION-COUNTS-A-COLD-PRIVATE-TARGET

- plan_source. D-7341 in pipeline-plan-1095, the 2026-12-20 incident in the implementation brief, and the original keeper digest preserved in the December 4 spec.
- base commit. 1d565231e3fac7a495063e288ea4d698a4f6bcb5
- card SHA-256. 3e14a1c4db04e0f927f398ff946fc0244b3c137b3030f9be712a6dedf0f0a82b
- tree SHA-256. 5eb429ee75c7dcdb9cf0586e8f1e39e6370103c6df7ced3b5b891368ededac37
- evidence_after_deploy. Record an admitted review-seat dry run on a worker with configured build mounts, with the absence of a managed target and without starting a seat.

## Objective

Prepare a review seat without requiring a managed Cargo target and admit an implement launch when its build mount satisfies the configured floors.

## Decision sources

D-7341 updates the December 4 specification for the review-seat incident. The launch request's role selects the review path (`rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch`, `src/plangraph/spawner/runner.py::SpawnerRunner.spawn`). The configured mount and its observed bytes remain inputs to native writer admission (`rust/worker-core/src/cargo_build_profile.rs::resolve_native_with`).

## State and ownership

A review launch neither selects a managed Cargo placement nor acquires a managed Cargo lease. Strip ambient target and pin variables during review environment preparation. The review harness may provide the isolated target attached to an explicitly test-enabled review (`src/plangraph/routing_support/claude_seat.py::configure_review_tests`). The existing harness owns that directory and its cleanup. Use the existing mount placement and lease lifetimes for implement launches (`rust/pg-spawnd/src/native_writer_commands.rs::execute`, `src/plangraph/spawner/runner.py::SpawnerRunner.spawn`).

## Call paths

Remove the mount admission from Rust launch-adapter review preparation, including the adapter reused for retry. Send the review environment and optional isolated test target as JSON on stdin to `host review-cargo-env` and read its UTF-8 JSON response. `pg-spawnd` and `plangraph` expose the same projection (`rust/worker-core/src/cargo_review_env.rs::project`). Use the configured `PLANGRAPH_BIN`, a `plangraph` on PATH, or the paired spawner helper. Preserve the lease path for liveness probes identified by `src/plangraph/spawner/probe_cleanup.py::OWNED` and for non-review runs.

## Reuse

Keep native writer admission on `cargo_build_target::resolve_native` and its existing host-profile and mount probe. Keep the review environment decision in the Rust host command and preserve the current isolated review test path. The native review prompt directs Cargo tests to the sandbox-provided target when available (`rust/pg-spawnd/src/native_writer_review.rs::review_prompt`).

## Tests

- `review_request_skips_cargo_admission_with_configured_mount` records the environment received by the adapter. The configured mount list is inherited, and the adapter receives no injected pin or target.
- `review_launch_without_a_cargo_pin` drives `SpawnerRunner.spawn` with a configured mount, no pin, and inherited target overrides. It replaces `tests/test_claude_child_env.py::test_spawn_path_child_env_is_exactly_the_allowlist`. The dry Claude launch preserves the expected environment, including inherited cache settings, and strips Cargo placement and fields outside the allowlist.
- `cargo_review_env::tests` covers inherited target removal, explicit and scratch-derived targets, compiler wrapper discovery, cache configuration, unavailable wrappers, and the `CARGO_INCREMENTAL` build and CI policies. `review_cargo_environment_cli_projects_scratch_target` exercises the installed `plangraph` command.
- `native_implement_admits_a_build_mount_with_136_gib_free` drives native admission with a writable, separate filesystem fixture and the incident's free-space reading. It verifies the admitted placement and a refusal after headroom drops below the configured floor.

## Non-goals

Worktree admission, remote placement policy, dedicated isolated test setup, compiler-cache sizing, reservation accounting, and deployment are outside this launch repair.

## Acceptance

Run the card's Rust targets and the requested format, lint, commit, documentation, and public scrub gates. The handoff carries the patch and transcripts for the operator's review.
