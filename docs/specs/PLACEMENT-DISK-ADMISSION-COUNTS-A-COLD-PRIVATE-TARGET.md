# PLACEMENT-DISK-ADMISSION-COUNTS-A-COLD-PRIVATE-TARGET

- plan_source. D-7341 in pipeline-plan-1095, the 2026-12-20 incident in the implementation brief, and the original keeper digest preserved in the December 4 spec.
- base commit. 1d565231e3fac7a495063e288ea4d698a4f6bcb5
- card SHA-256. d2950f8cdbdfd95aa42445e9004a05cefab0f904a110503abde2af9c0276de07
- tree SHA-256. e3810db3e0d797a9e1d917f345c12f8bc0be56f890bf61a1cf505927e436f083
- evidence_after_deploy. Record an admitted review-seat dry run on a worker with configured build mounts, with the absence of a managed target and without starting a seat.

## Objective

Prepare a review seat without requiring a managed Cargo target and admit an implement launch when its build mount satisfies the configured floors.

## Decision sources

D-7341 updates the December 4 specification for the review-seat incident. The launch request's role selects the review path (`rust/pg-spawnd/src/launch.rs::LaunchAdapter::request_for_launch`, `src/plangraph/spawner/runner.py::SpawnerRunner.spawn`). The configured mount and its observed bytes remain inputs to native writer admission (`rust/worker-core/src/cargo_build_profile.rs::resolve_native_with`).

## State and ownership

A normal review uses its explicitly supplied test target or a job-specific target under the launch temporary directory. The existing launch adapter scopes that directory to the run and owns cleanup (`src/plangraph/spawner/launch_spec.py::build`). The existing `cargo_child_env` uses the target without asking for an admitted mount. Probe-owned launches and all other roles receive null and use the existing managed placement, refusal, and lease path (`src/plangraph/spawner/leg_probe.py`, `src/plangraph/spawner/runner.py::SpawnerRunner.spawn`).

## Call paths

Rust launch-adapter review preparation and retry skip managed mount admission. The runner resolves `pg-spawnd` through `_projection_binary` and calls `host review-cargo-target` off the event loop. Rust returns only the target path or null as UTF-8 JSON. Both `pg-spawnd` and `plangraph` dispatch to the same Rust code. If the helper cannot respond, the target remains null and the existing admission checks apply.

Review r1: answered, the placement fixture in `tests/conftest.py` remains scoped to `host build-target`. The fleet helper exposes the Rust command at the checkout path `_projection_binary` already searches, including when a test replaces PATH and HOME.

Review r2: superseded by the target-path design. The target lookup exposes no admission errors to suppress. The established Python Cargo and compiler-cache environment code and its refusal handling remain in use by every launch. The duplicate Rust environment projection is removed.

## Reuse

Keep native writer admission on `cargo_build_target::resolve_native` and its existing host-profile and mount probe. Keep cache configuration and target environment exports in `src/plangraph/spawner/host_ready.py::cargo_child_env`. The native review prompt directs Cargo tests to the sandbox-provided target when available (`rust/pg-spawnd/src/native_writer_review.rs::review_prompt`).

## Tests

- `review_request_skips_cargo_admission_with_configured_mount` records the environment received by the adapter. The configured mount list is inherited, and the adapter receives no injected pin or target.
- `review_launch_without_a_cargo_pin` drives `SpawnerRunner.spawn` with a configured mount and no pin, verifies that `cargo_child_env` receives a private target, and checks the resulting Cargo environment. Its probe-owned review exercises the existing missing-pin refusal.
- `review_cargo_target::tests` covers explicit and job-derived review paths, null for writers and probes, and invalid job IDs. `review_cargo_target_cli_returns_an_isolated_path` checks the installed `plangraph` command.
- `native_implement_admits_a_build_mount_with_136_gib_free` drives native admission with a writable, separate filesystem fixture and the incident's free-space reading. It verifies the admitted placement and a refusal after headroom drops below the configured floor.

## Non-goals

Worktree admission, remote placement policy, dedicated isolated test setup, compiler-cache sizing, reservation accounting, and deployment are outside this launch repair.

## Acceptance

Run the card's Rust targets and the requested format, lint, commit, documentation, and public scrub gates. The handoff carries the patch and transcripts for the operator's review.
