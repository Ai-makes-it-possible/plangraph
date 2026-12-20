# PLACEMENT-DISK-ADMISSION-COUNTS-A-COLD-PRIVATE-TARGET

- plan_source. D-7341 in pipeline-plan-1095, the 2026-12-20 incident in the implementation brief, and the original keeper digest preserved in the December 4 spec.
- base commit. 1d565231e3fac7a495063e288ea4d698a4f6bcb5
- card SHA-256. cc0e7ffc43198fc40c62c196ed3260b62f2e50a7001907e40119cd0dc0bffaaf
- tree SHA-256. 06ce8c7708eae64de5e02c50fea3adec52143bb6eccfb2ae18c57522d8d8f9a3
- evidence_after_deploy. Record an admitted review-seat dry run on a worker with configured build mounts, with the absence of a managed target and without starting a seat.

## Objective

Prepare a review seat without requiring a managed Cargo target and admit an implement launch when its build mount satisfies the configured floors.

## Decision sources

D-7341 updates the December 4 specification for the review-seat incident. The launch request's role selects the review path (`rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch`, `src/plangraph/spawner/runner.py::SpawnerRunner.spawn`). The configured mount and its observed bytes remain inputs to native writer admission (`rust/worker-core/src/cargo_build_profile.rs::resolve_native_with`).

## State and ownership

A normal review strips ambient Cargo placement and skips the shared lease. Rust returns the explicit or sandbox scratch target when provided by the harness (`src/plangraph/routing_support/claude_seat.py::configure_review_tests`). Otherwise it returns the review workspace's default `target` path and leaves the Cargo target variables unset. The existing harness owns any scratch directory and its cleanup. A probe-owned launch or non-review launch returns a null lease-routing target, so the existing Python guard acquires the shared lease before dispatch. Writers retain the admitted Cargo target in the child environment (`rust/pg-spawnd/src/native_writer_commands.rs::execute`, `src/plangraph/spawner/runner.py::SpawnerRunner.spawn`).

## Call paths

Rust launch-adapter review preparation and retry skip managed mount admission. The runner resolves `pg-spawnd` through `_projection_binary` and sends the launch variables to `host review-cargo-env --launch` as JSON on stdin. The UTF-8 response is a pair containing the child environment and the path or null consumed by the existing lease guard. Both `pg-spawnd` and `plangraph` dispatch to the same Rust code.

Review r1: answered, the placement fixture in `tests/conftest.py` remains scoped to `host build-target`. The fleet helper exposes the Rust command at the checkout path `_projection_binary` already searches, including when a test replaces PATH and HOME.

Review r1: answered, a missing, stale, or slow projection helper leaves `child_env` and `review_target` as computed before the call. The runner continues through its existing harness and dispatch checks.

## Reuse

Keep native writer admission on `cargo_build_target::resolve_native` and its existing host-profile and mount probe. Keep the review environment decision in the Rust host command and preserve the current isolated review test path. The native review prompt directs Cargo tests to the sandbox-provided target when available (`rust/pg-spawnd/src/native_writer_review.rs::review_prompt`).

## Tests

- `review_request_skips_cargo_admission_with_configured_mount` records the environment received by the adapter. The configured mount list is inherited, and the adapter receives no injected pin or target.
- `review_launch_without_a_cargo_pin` drives `SpawnerRunner.spawn` with a configured mount, no pin, and inherited target overrides. It replaces `tests/test_claude_child_env.py::test_spawn_path_child_env_is_exactly_the_allowlist`. The dry Claude launch preserves the expected environment, including inherited cache settings, and strips Cargo placement and fields outside the allowlist.
- `cargo_review_env::tests` covers inherited target removal, explicit and scratch-derived targets, compiler wrapper discovery, cache configuration, unavailable wrappers, and the `CARGO_INCREMENTAL` build and CI policies. `review_cargo_environment_cli_projects_scratch_target` and `review_cargo_launch_cli_routes_shared_leases` exercise the installed `plangraph` command and the runner's path-or-null reply.
- `review_launch_keeps_its_prepared_environment_on_helper_failure` drives the runner with unavailable, stale, and slow helpers and verifies its prepared target reaches the launch spec.
- `native_implement_admits_a_build_mount_with_136_gib_free` drives native admission with a writable, separate filesystem fixture and the incident's free-space reading. It verifies the admitted placement and a refusal after headroom drops below the configured floor.

## Non-goals

Worktree admission, remote placement policy, dedicated isolated test setup, compiler-cache sizing, reservation accounting, and deployment are outside this launch repair.

## Acceptance

Run the card's Rust targets and the requested format, lint, commit, documentation, and public scrub gates. The handoff carries the patch and transcripts for the operator's review.
